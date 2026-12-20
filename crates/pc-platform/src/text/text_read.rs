//! 块读：**一次只读一块，边界严格按块大小，不漂移**。
//!
//! ## 三件事必须在这一层做对
//!
//! 1. **编码接续**：5 MB 的刀口可能正好劈开一个汉字。劈开的字节不能扔，
//!    要留到下一块拼回去（`carry_len` 算"尾部有几个字节不完整"）。
//! 2. **行尾接续**：块尾是 `\r`、下一块开头是 `\n`，它们是**一个**行尾。
//!    不接的话每块边界多一个空行，一千块就多一千行。
//! 3. **毛刺**（跨块的半行）：块首/块尾那条不完整的行要单独交出去，
//!    由调用方交给毛刺池配对（见 [`pc_core::fringe`]）。
//!
//! 前两件是"字节/字符"层面，第三件是"行"层面。**别混**：编码接续做错会出乱码，
//! 行接续做错会多行/少行，毛刺不交会丢行——三种症状完全不同，混在一起查最难。
//!
//! ## 为什么不按块大小挑"漂亮的"边界
//!
//! 允许"往前/往后挪一点让边界落在行尾"会让块边界浮动，游标跟着漂，
//! 导航与保存位置全要重算。这里的取舍是：**边界一寸不动，毛刺交给池子**。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use pc_core::text::carry_len;

use pc_core::window::{Overlap, OverlapStop, Row};

use crate::text_load::{decode_as, probe, tail_kind, Detected, LoadError};

/// **对齐上下文**：每块往前多读多少行（只给对齐用，不进正文）。
///
/// 为什么是行数不是字节：两侧累计行数差 Δ 只与增删有关、与块大小无关；块内能吸收
/// 多大 Δ 才看行长。按行数给，512 行在"代码 40 B/行"下是 20 KB、在"宽表 1 KB/行"下
/// 是 512 KB，**代价恒定**（读盘增量 1%~10%）；按字节给就变成"宽表只有 50 行上下文"。
///
/// 512 的依据：Beyond Compare 的 `Skew Tolerance` 默认 2000 行，取它的 1/4，
/// 留四倍余量。
pub const OVERLAP_ROWS: usize = 512;

/// 重叠区**最多往回读多少字节**（成本上限）。
///
/// 凑不满 512 行时按这个收口：行很宽（宽表 1 KB/行 → 512 行 = 512 KB）够用；
/// 再宽就是"一条行比窗口还长"（巨行），那本来就不该当上下文——巨行的段不是行首，
/// 拿它当"上一行"会给块首行一个假前驱，造出伪配对。
pub const OVERLAP_MAX_BYTES: u64 = 1024 * 1024;

/// 一次往回扩多少字节：64 KB → 256 KB → 1 MB（三次就到底）。
///
/// 起点就取 64 KB 而不是"先 512 行再涨"：50 B/行的文件 512 行才 25 KB，
/// 64 KB 一次就够，绝大多数块只多读一次盘。只有宽行才需要第二轮。
const OVERLAP_FIRST_BYTES: u64 = 64 * 1024;

/// 读出来的一块。
///
/// `lines` 里**只有完整的行**；首尾半句分别放在 `head` / `tail`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockRead {
    pub index: usize,
    pub rows: Vec<Row>,
    /// 块首半句（上一块没有以换行结尾时才有）。
    pub head: Option<String>,
    /// 头毛刺那一行**在文件里的行尾**（拼出的那一行的 `eol` 用它）。
    ///
    /// 以前只传文本、把行尾扔了，拼出来的行 `eol = None`，判"算不算同一行"
    /// 时与整篇（`Lf`）不一致 → **每块首行都被判成"改过"**（实测 100 条）。
    pub head_eol: pc_core::eol::Eol,
    /// 块尾半句（本块不以换行结尾、且后面还有数据时才有）。
    pub tail: Option<String>,
    /// 尾毛刺的**行首字节偏移**（拼出的那一行用它当 `origin`）。
    pub tail_origin: u64,
    /// 头毛刺的**行首字节偏移**（= 本块块首；"假毛刺"自成一行时用它）。
    pub head_origin: u64,
    /// 这块实际读了多少字节。
    pub bytes: u64,
    /// 块首相位**是否确定**（`false` = GBK 且块里一个硬锚点都没有，也没扫过）。
    ///
    /// 这种情况下我们仍按 0 解（当块首是字符边界），但**必须让调用方知道**
    /// 这是假设而不是事实：界面上可以给一个"本块起始可能有半个字"的提示，
    /// 而不是悄悄错一个字（那种错没人能发现）。
    pub phase_known: bool,
    /// **本块整块是同一行的一部分**（块内一个行尾都没有）——巨行的一段。
    ///
    /// 调用方据此告诉毛刺池"别配对，各成一段"（`BlockEdges::segment`）。
    pub is_segment: bool,
    /// 本块末尾**不在行尾**（后面还有同一行的内容）。
    ///
    /// 与 `tail.is_some()` 不同：巨行段不交毛刺，但它显然没在行尾结束。
    /// 游标的 `tail_open` 要的是这个意思。
    pub tail_open: bool,
    /// 块前那 512 行（**只给对齐用**，不进正文、不算行数）。
    ///
    /// 由旧到新，最后一条紧挨块首。块 0 恒为空（`stop = Start`）。
    pub overlap: Overlap,
}

/// 把一次读块的结果交给窗口——**唯一正确姿势**。
///
/// 巨行段必须用 `BlockEdges::segment`（告诉池子"别配对，这一段自己成行"），
/// 别的块照旧交毛刺。四个调用点（载入 / 推进 / 跳转 / 重建）都走这里，
/// 免得某一处忘了带标记——那会让巨行段被拼回一行，内存又回到整行那么大。
pub fn accept_read(
    window: &mut pc_core::window::RowWindow,
    b: BlockRead,
    cursor: &mut pc_core::cursor::Cursor,
) -> Vec<pc_core::fringe::Fix> {
    let index = b.index;
    let edges = if b.is_segment {
        pc_core::fringe::BlockEdges::segment(index)
    } else {
        let mut e = pc_core::fringe::BlockEdges::new(index, b.head, b.tail);
        // **两端的行首偏移**：尾毛刺的偏移就是拼出来那一行的 `origin`
        // （行首在**本块**里）；头毛刺的偏移是"假毛刺自成一行"时的 `origin`。
        e.tail_origin = b.tail_origin;
        e.head_origin = b.head_origin;
        e.head_eol = b.head_eol;
        e
    };
    let fixes = window.accept(
        pc_core::window::Block {
            index,
            rows: std::rc::Rc::new(b.rows),
            // 上下文跟着块进窗口（不进正文）；比较层按块号取它。
            overlap: b.overlap,
        },
        edges,
    );
    // ---- 行数与"末尾敞着"在这儿一次记全 ----
    //
    // 只有读块的人知道这两件事（`tail_open` 在读取器/毛刺池那一侧，窗口里没有），
    // 所以**只在这一处写**，四个读块调用点都必须走它。
    //
    // `tail_open` 的口径是"**这块能不能独立重放**"，不是"这块的末行有没有行尾"：
    //   - 巨行段（整块同一行）→ 自己能独立重放 → `false`（读取器直接给 false）；
    //   - 尾毛刺被下文判定成"自成一行的段"（`Fix::TailSegment`）→ 也是自己一行 → `false`；
    //   - 只有"末行真的会被下一块拼走"才是 `true`。
    //
    // 口径混了会怎样：保存时单元会往前/往后多扩一块，把那段自己的字节又算进别人的行里
    // ——改一行，隔壁段被覆盖（2026-11-20 的巨行毁行就是这么来的）。
    if let Some(n) = window.census_of(index) {
        cursor.set(index, n as u32);
    }
    cursor.set_tail_open(index, b.tail_open);
    for f in &fixes {
        if let pc_core::fringe::Fix::TailSegment(k, _) = f {
            // 上一块那半截成了自己的一行 → 上一块不再"敞着"，
            // 行数也 +1（`apply` 已经把窗口的账加了，这里跟上游标）
            cursor.set_tail_open(*k, false);
            if let Some(n) = window.census_of(*k) {
                cursor.set(*k, n as u32);
            }
        }
    }
    fixes
}

/// 按固定块大小读文件的读手。
pub struct BlockReader {
    file: File,
    block_bytes: u64,
    total_bytes: u64,
    enc: Detected,
    codepage: Option<u32>,
    /// 上一块尾部不完整的**字节**（半个字），下一块开头拼回去。
    carry_bytes: Vec<u8>,
    /// 上一块尾部留了个 `\r`（可能和下一块开头的 `\n` 是一个行尾）。
    carry_cr: bool,
    /// 上一块是否以**真行尾**结束（决定本块首段是不是续段）。
    ///
    /// 注意"真"字：巨行段与下一块之间是**假的行边界**，那里必须记 `false`，
    /// 否则下一块会把自己当成"从行首开始"，那一段就会被当成完整行。
    prev_ends_newline: bool,
    /// 上一块是不是**巨行段**（整块同一条行）。
    ///
    /// 有它，本块才知道"我开头那一截是续段"（`head_cut`），而不是一条完整行。
    /// 三个跟巨行有关的字段（组号 / 满块标记 / 待拼尾毛刺）都随着
    /// "不允许跨块巨行"这条规则一起删了——现在不需要"正在进行的巨行"这个概念。
    prev_is_segment: bool,
    seg_cache: std::collections::HashMap<u32, bool>,
    /// 上一块是不是"**满块且块内无行尾**"。
    ///
    /// 这是巨行的**门槛**：单个"整块无行尾"的块**不足以**判定巨行——一条刚好
    /// 占满一块的短行也是这个形状，把它拆成两段就白拆了（毛刺池收不到毛刺、
    /// 显示还多出假行）。只有**连续两块**都是同一行，这一行才真的比一块长。
    prev_full_no_nl: bool,
    /// 每块往前多读几行**对齐上下文**（`0` = 不读）。默认 [`OVERLAP_ROWS`]。
    ///
    /// 关掉它的唯一场合是"这个文件不做比较"（只读浏览）：多读那一截纯属白花。
    overlap_rows: usize,
}

impl BlockReader {
    /// 打开并**先判编码**（只读前 64 KB，不解全文）。
    pub fn open(path: &str, block_bytes: u64) -> Result<Self, LoadError> {
        let mut file = File::open(path).map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
        let total_bytes = file
            .metadata()
            .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?
            .len();
        let mut head = vec![0u8; (64 * 1024).min(total_bytes as usize)];
        if !head.is_empty() {
            file.read_exact(&mut head)
                .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
        }
        let (enc, codepage) = probe(&head);
        Ok(Self {
            file,
            block_bytes: block_bytes.max(1),
            total_bytes,
            enc,
            codepage,
            carry_bytes: Vec::new(),
            carry_cr: false,
            prev_ends_newline: true, // 文件开头就是行首
            prev_is_segment: false,
            seg_cache: std::collections::HashMap::new(),
            prev_full_no_nl: false,
            // 诊断口能覆盖（`--diag-overlap 0` = 不读上下文，供判据做对照）。
            // 放在这里而不是两个调用点：读块只有这一个入口，漏一处就是"某个页面
            // 的重载路径没有上下文"，症状只在超大比较里出现。
            overlap_rows: crate::diag::get().overlap_rows.unwrap_or(OVERLAP_ROWS),
        })
    }

    /// 改"每块往前多读几行"（`0` = 关掉）。
    ///
    /// 判据要能把它关掉做对照（"读出来的行数一模一样，只是少了上下文"），
    /// 这条对照能证明重叠**没有**动正文。
    pub fn set_overlap_rows(&mut self, n: usize) {
        self.overlap_rows = n;
    }

    /// 当前设的重叠行数。
    pub fn overlap_rows(&self) -> usize {
        self.overlap_rows
    }

    pub fn encoding(&self) -> Detected {
        self.enc
    }

    pub fn codepage(&self) -> Option<u32> {
        self.codepage
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// 一共几块（整块向上取整）。
    /// 第 `index` 块的**原始字节**（不解码、不切行）。
    ///
    /// 保存时"没改的块原样搬字节"用它：走解码路径再写回去，UTF-16 文件会变样。
    pub fn read_raw(&mut self, index: usize) -> Result<Vec<u8>, LoadError> {
        let start = index as u64 * self.block_bytes;
        let end = ((index as u64 + 1) * self.block_bytes).min(self.total_bytes);
        if start >= end {
            return Ok(Vec::new());
        }
        let mut buf = vec![0u8; (end - start) as usize];
        self.file
            .seek(SeekFrom::Start(start))
            .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
        self.file
            .read_exact(&mut buf)
            .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
        Ok(buf)
    }

    fn byte_at(&mut self, off: u64) -> Option<u8> {
        if off >= self.total_bytes { return None; }
        let mut b = [0u8; 1];
        self.file.seek(SeekFrom::Start(off)).ok()?;
        self.file.read_exact(&mut b).ok()?;
        Some(b[0])
    }

    pub fn block_count(&self) -> usize {
        if self.total_bytes == 0 {
            return 0;
        }
        self.total_bytes.div_ceil(self.block_bytes) as usize
    }

    /// **跳到任意块读**（拖拽/百分比跳转用）：读之前先把接续状态**重置**。
    ///
    /// ## 为什么必须重置
    ///
    /// `read()` 依赖上一块留下的 `carry`（半个字）、`carry_cr`、`prev_ends_newline`。
    /// 跳读时这些状态指向的是**另一处**，拿它们去解这一块必然错（乱码或错行）。
    ///
    /// ## 重置后还差什么
    ///
    /// `prev_ends_newline`（这一块的首行是不是半句）可以往前**探一个字节**判断——
    /// 上一字节不是行尾，那本块首行就是半句。探不到就保守当"是行边界"。
    ///
    /// **仍有一个已知代价**：块边界正好劈开一个多字节字符时，跳读会看到
    /// 一个替换符（因为那半个字在上一块里，没带过来）。顺序读没有这个问题。
    /// 这条写在这里，是因为它**不是**能靠"再读一点"修好的——那等于退化成顺序读。
    pub fn read_at(&mut self, index: usize) -> Result<BlockRead, LoadError> {
        self.read_at_with_lead(index, 0)
    }

    /// 跳读，并**补上块首那半个字**（`lead` = 上一个字在本块之前有几个字节）。
    ///
    /// `lead` 由扫描给出（`ScanResult.lead`）——顺序扫过一遍是唯一能知道 GBK 相位的
    /// 地方。**块网格不动**：仍然从 `index × 块大小` 开始，只是多读那 1~3 个字节。
    ///
    /// 曾经试过"退到最近换行"：块起点会漂移，块号不再由位置决定（跳转/地址全乱），
    /// 而且整块无换行（不分行文件）时根本没有换行可退。
    pub fn read_at_with_lead(
        &mut self,
        index: usize,
        lead: u8,
    ) -> Result<BlockRead, LoadError> {
        let mut lead = lead;
        use std::io::{Read as _, Seek as _};
        let start = index as u64 * self.block_bytes;
        // 探上一字节：不是行尾 → 本块首行是半句
        self.prev_ends_newline = true;
        if index > 0 && start > 0 {
            self.file
                .seek(SeekFrom::Start(start - 1))
                .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
            let mut one = [0u8; 1];
            if self.file.read_exact(&mut one).is_ok() {
                self.prev_ends_newline = one[0] == b'\n' || one[0] == b'\r';
            }
        }
        // 相位是否确定：**局部变量**，随这次读的结果返回（以前是读者上的字段，
        // 读一次就得复位，漏了就串到下一次读）
        let mut phase_now = true;
        let mut cut: u64 = 0;
        self.carry_bytes.clear();
        self.carry_cr = false;
        self.prev_is_segment = false;
        // 跳读之后不知道邻居长什么样：门槛状态一起清掉，别拿旧块的结论判新块
        self.prev_full_no_nl = false;
        // **退到字符边界**：块起点可能落在多字节字符中间（编码层），
        // 那不是"半行"，不能丢给毛刺池（池里是文本，表达不了半个字节）。
        // 做法：往前多读几个字节，找出这个字符的起点，从起点开始解。
        if start > 0 {
            let back = 3u64.min(start); // UTF-8 单字最长 4 字节，往前看 3 个足够
            self.file
                .seek(SeekFrom::Start(start - back))
                .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
            let mut look = vec![0u8; (back + self.block_bytes.min(64)) as usize];
            let want = look.len() as u64;
            let got = self
                .file
                .read(&mut look)
                .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
            look.truncate(got);
            let s = back as usize;
            if s < look.len() {
                if let Some(start_at) = char_start_in(&look, s, self.enc) {
                    if start_at < s {
                        // 这个字横跨边界：它的前半截在上一块里，补进 carry 一起解
                        self.carry_bytes = look[start_at..s].to_vec();
                    }
                }
            }
            // **ANSI/GBK：就地判**。块里只要有标点/空格/换行（`< 0x40`，永远不可能
            // 当尾字节），就能用约束把错误假设排除掉，不必等扫描。
            // 只有"整块纯汉字、一个 ASCII 都没有"时才判不出来（返回 None）→ 用扫描值。
            if lead == 0 && matches!(self.enc, Detected::Ansi) {
                let probe = self
                    .block_bytes
                    .min(8192)
                    .min(self.total_bytes.saturating_sub(start));
                if probe > 1 {
                    let mut buf = vec![0u8; probe as usize];
                    self.file
                        .seek(SeekFrom::Start(start))
                        .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
                    let n = self
                        .file
                        .read(&mut buf)
                        .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
                    buf.truncate(n);
                    match gbk_lead_of(&buf) {
                        Some(k) => {
                            lead = k;
                        }
                        // 判不出来：仍按 0 解，但**记下来**，别假装确定
                        None => phase_now = false,
                    }
                }
            }
            // **扫描给了相位就照它补**（GBK 唯一可靠的来源）；
            // 没给（未扫描）时，UTF-8/UTF-16 还能本地判，ANSI 只能按 0 处理
            // ——那意味着 GBK 未扫描时跳读可能整块错位，所以调用方**应先扫**。
            if lead > 0 && (lead as u64) <= start {
                let from = start - lead as u64;
                let mut buf = vec![0u8; lead as usize];
                self.file
                    .seek(SeekFrom::Start(from))
                    .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
                let n = self
                    .file
                    .read(&mut buf)
                    .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
                buf.truncate(n);
                self.carry_bytes = buf;
                // **块尾少读同样多**：跨度守恒，块网格不漂
                cut = lead as u64;
            }
            // 探不到就按"块首是行首"处理（保守：多出一条半句行，不会多出一个字）
            let _ = want;
        }
        self.read_with_cut(index, cut, phase_now)
    }

    /// 读第 `index` 块。
    ///
    /// ⚠ 有状态：`carry_bytes`/`carry_cr` 靠上一块留下来。**乱序读也对**，
    /// 因为接续只依赖"上一块"的字节——但跳读时上一块没读过，接续就断了。
    /// 所以调用方要么顺序读，要么在读之前先把 `index-1` 读出来（预取就是这么做的）。
    pub fn read(&mut self, index: usize) -> Result<BlockRead, LoadError> {
        self.read_with_cut(index, 0, true)
    }

    /// 读块前那 [`OVERLAP_ROWS`] 行（**只给对齐用**）。
    ///
    /// ## 为什么要往回读
    ///
    /// 比较是按块跑的（5 MB 一段），而两侧累计行数差 Δ 是**跨块累积**的。每跨一个
    /// 边界，段内的对齐被切断一次，边界处宽度等于 Δ 的那段会被两侧各判"独有"——
    /// 界面上不是全红，是一片看着像真的**假缺行**，还会进统计与导航。
    ///
    /// 接回它的办法是"每块往前多带 512 行当上下文"，不是加大块：块加大只能让假缺口
    /// 变稀（Δ 与块大小无关，块决定的是"能吸收多大 Δ"），消不掉。
    ///
    /// ## 怎么找回"512 行"
    ///
    /// 行是变长的，往回走只能按字节扩：64 KB → 256 KB → 1 MB，每轮解码后数行尾。
    /// 三条停法（`stop` 会说清是哪一条）：
    ///
    /// - `Rows`：凑够了；
    /// - `Start`：到文件头（块 0 也走这条，块 0 没有"前面"）；
    /// - `LongLine` / `ByteCap`：窗口涨到上限还凑不满——撞上一条比窗口还长的行，
    ///   或者行太宽。**不给就不给**：巨行的段不是行首，当"上一行"会造出伪配对。
    ///
    /// ## 窗口起点落在半个字里怎么办
    ///
    /// 第一段会被丢掉（它本来就是被截断的半行），所以 UTF-8 的乱码只落在丢掉的那段。
    /// 两种编码要额外对齐：UTF-16 起点必须是偶数（否则整窗每个码元都反了）；
    /// GBK 用 [`gbk_lead_of`] 判"这一字节是不是上一个字的尾巴"，是就跳过去
    /// （GBK 的相位一错，整窗都错，不像 UTF-8 会自己找回来）。
    fn overlap_before(&mut self, index: usize, start: u64) -> Result<Overlap, LoadError> {
        let want = self.overlap_rows;
        if want == 0 || index == 0 || start == 0 {
            return Ok(Overlap {
                rows: Vec::new(),
                stop: if want == 0 {
                    OverlapStop::Off
                } else {
                    OverlapStop::Start
                },
            });
        }
        let utf16 = matches!(
            self.enc,
            Detected::Utf16Le | Detected::Utf16LeNoBom | Detected::Utf16Be | Detected::Utf16BeNoBom
        );
        let mut win = OVERLAP_FIRST_BYTES;
        loop {
            let mut from = start.saturating_sub(win);
            // UTF-16：起点必须落在码元边界上。文件从 0 字节起，所以"绝对偶数"就是对齐。
            if utf16 && from % 2 == 1 {
                from -= 1;
            }
            let mut buf = vec![0u8; (start - from) as usize];
            self.file
                .seek(SeekFrom::Start(from))
                .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
            self.file
                .read_exact(&mut buf)
                .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
            // GBK：这一字节若是上一个字的尾字节，跳过它再解（否则整窗错位）。
            if matches!(self.enc, Detected::Ansi) && !buf.is_empty() && starts_on_tail_byte(&buf) {
                buf.remove(0);
            }
            let text = decode_as(&buf, self.enc, self.codepage);
            // 只收"后面确实有行尾"的段：末尾那截没有行尾的，是块首那一行的前半部分，
            // 它是**正文**，不是上下文。
            let mut rows = complete_lines(&text);
            if from > 0 && !rows.is_empty() {
                // 第一段可能被窗口劈开（也可能正好在行首，那就白丢一行——
                // 丢一条只让重叠变成 511，下一轮会补回来）。
                rows.remove(0);
            }
            if rows.len() >= want {
                rows.drain(..rows.len() - want);
                return Ok(Overlap {
                    rows: rows.into_iter().map(Row::normal).collect(),
                    stop: OverlapStop::Rows,
                });
            }
            if from == 0 {
                // 到文件头了。**一条完整行都没有**说明块首那一行的前半截一直延伸到
                // 文件开头——那是一条比块还长的行（巨行），不是"文件很短"。
                let stop = if rows.is_empty() {
                    OverlapStop::LongLine
                } else {
                    OverlapStop::Start
                };
                return Ok(Overlap {
                    rows: rows.into_iter().map(Row::normal).collect(),
                    stop,
                });
            }
            if win >= OVERLAP_MAX_BYTES {
                let stop = if rows.is_empty() {
                    OverlapStop::LongLine
                } else {
                    OverlapStop::ByteCap
                };
                return Ok(Overlap {
                    rows: rows.into_iter().map(Row::normal).collect(),
                    stop,
                });
            }
            win = (win * 4).min(OVERLAP_MAX_BYTES);
        }
    }

    /// 同 [`Self::read`]，但块尾**少读 `cut` 个字节**（跳读补了块首之后用）。
    ///
    /// 这个参数以前是 readers 上的 `len_override` 字段：读一次就得记得复位，
    /// 漏复位就会串到下一次读（"读一个块、改另一个块"这类最难查的错）。
    /// **一次性的东西就该当参数传**，不进结构体。
    fn read_with_cut(
        &mut self,
        index: usize,
        cut: u64,
        phase_known: bool,
    ) -> Result<BlockRead, LoadError> {
        let start = index as u64 * self.block_bytes;
        if start >= self.total_bytes {
            return Err(LoadError::Io(pc_core::IoCause::invalid(format!(
                "block {index} past end ({} bytes)",
                self.total_bytes
            ))));
        }
        let mut len = self.block_bytes.min(self.total_bytes - start);
        // 跳读时块首补了 `lead` 个字节，块尾就**少读同样多**——
        // 这样这一块的总跨度仍然是 `block_bytes`，块网格不漂移。
        // （多读一截而不截尾，块就会越滚越大：实测块号与字节位置的对应会偏。）
        len = len.saturating_sub(cut);
        // 对齐上下文：先读（它只碰 `self.file` 的读指针，不碰 carry 状态），
        // 后面这一块自己会重新 seek 到 `start`。
        let overlap = self.overlap_before(index, start)?;
        self.file
            .seek(SeekFrom::Start(start))
            .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
        let mut raw = vec![0u8; len as usize];
        self.file
            .read_exact(&mut raw)
            .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;

        let is_last = start + len >= self.total_bytes;

        // 1) 编码接续：把上一块留下的半个字补到前面
        let mut buf = std::mem::take(&mut self.carry_bytes);
        buf.extend_from_slice(&raw);

        // 2) 算出这一块尾部有几个字节属于"下一个字"，留给下一块
        let tail_bytes = if is_last {
            0
        } else {
            carry_len(&buf, tail_kind(self.enc))
        };
        let split = buf.len() - tail_bytes;
        let complete: Vec<u8> = buf[..split].to_vec();
        self.carry_bytes = buf[split..].to_vec();

        // 3) 解码（块 0 要剥 BOM：它会被解成一个 U+FEFF 字符）
        let mut text = decode_as(&complete, self.enc, self.codepage);
        if index == 0 {
            if let Some(rest) = text.strip_prefix('\u{FEFF}') {
                text = rest.to_string();
            }
        }

        // 4) 行尾接续。上一块尾那个 `\r` 已经把它那一行结掉了（它按"完整行"交出去了），
        //    所以这一块开头若是 `\n`，它是那一个行尾的另一半——**吃掉它**。
        //    补一个 `\r` 回来再切行，会凭空切出一个空行（实测：`a\r\n` 变三行）。
        if self.carry_cr {
            self.carry_cr = false;
            if text.starts_with('\n') {
                text.remove(0);
            }
        }
        // 本块尾巴若停在 `\r` 上，留到下一块判断它是 `\r\n` 还是孤立 `\r`；
        // 但它**确实结掉了本块最后一行**，所以算"以换行结尾"。
        //
        // 行首吃掉的 `\n` 不能算——它属于上一行的行尾（第一版把它算进来，
        // 结果块 1 的 "b" 被当成完整行，块 2 的 `\r\n` 又单独成一个空行）。
        let mut tail_cr = false;
        if !is_last && text.ends_with('\r') {
            text.pop();
            self.carry_cr = true;
            tail_cr = true;
        }
        let ends_newline = tail_cr || text.ends_with('\n');

        // 5) 切行 + 定毛刺
        //
        // **巨行（一条比一块长的行）：每块一段、各自成行**（2026-11-20 搭档定：
        // 不允许"跨块的巨行"存在）。
        //
        // 判定**不是**"本块自己长什么样"，而是"**这一行跨了几块**"：
        //
        //   ├ 本块满块 + 块内无任何行尾（`\n`/`\r`/尾 `\r` 都算行尾）
        //   └ 且上一块也是（于是这一行至少两块长）
        //        → 这一段是巨行的段：head_cut = 前面还有段，tail_cut = 后面还有段
        //
        // 只满足前一半（本块整块无行尾、上一块有行尾）**不算巨行**：那可能只是
        // 一条刚好占满一块的短行，拆了它，下一块那半截就再也拼不回去
        // （毛刺池收不到毛刺，显示还多出假行）。这种情况照旧交尾毛刺、等池子配对。
        //
        // 反方向同理：块首那一截只有"**上一块是巨行段**"时才自己成行
        // （见下面 `prev_is_segment` 那一支），否则一律交头毛刺进池。
        //
        // 为什么不把巨行拼成一行：那要把整行物化成一个 String，100 MB 的单行
        // 就是 100 MB 内存，与"不驻留全文"直接冲突。代价是显示行 ≠ 文件行
        // （界面上标"续"），换来的是一条行再长也只是一段的内存。
        // 块内**一个行尾都没有**（`\r` 也算行尾：CRLF 被劈开时，尾那个 `\r`
        // 已经由 `tail_cr` 结掉了，本块其实是在行尾结束的）。
        // 少了 `!tail_cr` 这一项，块大小很小时（比如 2 字节）会把"a\r"这种
        // 正常行尾误判成"整块无行尾"，于是下一块被当成巨行段。
        // 本块块首的文件字节偏移（两个 BlockRead 构造点都要用）。
        let at0 = index as u64 * self.block_bytes;
        let no_eol_inside = !text.contains('\n') && !text.contains('\r') && !tail_cr;
        let full = len == self.block_bytes;
        // **巨行的门槛：连续两块都是同一行**。
        //
        // 为什么不能"只要本块无行尾就算"：一条正好占满一块的短行也是这个形状，
        // 拆了它，下一块那半截就再也拼不回去（毛刺池收不到毛刺）。
        // "5 MB + 7 字节"这种行：本块无行尾、下一块有行尾 → **不算巨行**，
        // 照旧拼成一行（物化一块，可接受）；真跨两块以上才拆段。
        let boundary_next = if full && no_eol_inside && !is_last {
            matches!(self.byte_at((index as u64 + 1) * self.block_bytes), Some(b'\n') | Some(b'\r'))
        } else { false };
        let computed = no_eol_inside && full && !is_last && !boundary_next;
        let is_segment = computed || self.seg_cache.get(&(index as u32)).copied().unwrap_or(false);
        self.seg_cache.insert(index as u32, is_segment);
        if is_segment {
            let head_cut = index > 0
                && !matches!(self.byte_at(index as u64 * self.block_bytes - 1), Some(b'\n') | Some(b'\r'));
            // 段一定"尾被截"：能进这个分支的前提就是 `!is_last`——
            // 文件最后一块不可能是段（它后面没有段的可能，`is_segment` 里带了这个条件）。
            let tail_cut = true;
            // 段与段之间是**假的行边界**：下一块要知道"我开头那截是续段"
            self.prev_ends_newline = false;
            self.prev_is_segment = true;
            return Ok(BlockRead {
                index,
                rows: vec![Row::long_line(text, head_cut, tail_cut)],
                head: None,
                head_eol: pc_core::eol::Eol::None,
                tail: None,
                tail_origin: at0,
                head_origin: at0,
                bytes: len,
                // 整块纯汉字的 GBK 段照样判不出相位：别静默按 0 解
                phase_known,
                is_segment: true,
                // 这一段自己能独立重放：保存时**不许**把单元往后扩，
                // 不然下一段的字节会被算进这一段的行里（改一行吃一段）。
                tail_open: false,
                overlap,
            });
        }

        // 没进段分支 → 只记下"本块满块且无行尾"，等下一块来判
        self.prev_full_no_nl = full && no_eol_inside && !is_last;

        let mut segs = split_lines_with_offsets(&text);
        let mut head = None;
        let mut head_eol = pc_core::eol::Eol::None;
        // 尾毛刺：**连行首偏移一起留着**（拼出的那一行的 `origin` 就是它）。
        let mut tail: Option<(String, usize)> = None;
        let mut rows: Vec<Row> = Vec::new();
        // 行首的文件字节 = 块起点 + 段内偏移（UTF-8 下精确；别的编码见 `Row.origin` 的说明）。
        let block_base = index as u64 * self.block_bytes;
        let at = |off: usize| block_base + off as u64;
        if index > 0 && !self.prev_ends_newline && !segs.is_empty() {
            let prev_seg = self.seg_cache.get(&(index as u32).saturating_sub(1)).copied().unwrap_or(false);
            if prev_seg || self.prev_is_segment {
                // 上一块是巨行段：这一截是它的**续段**，自己成一行（头被截）。
                // 不进毛刺池——池子是给"普通跨块行"用的，那种行两块就够长，
                // 拼起来不心疼；巨行的段拼起来就是整行。
                let (t, _, _) = segs.remove(0);
                rows.push(Row::long_line(t, true, false));
            } else {
                // 首段是上一块那一行的后半截（普通跨块行，等池子配对）
                let (t, _off, e) = segs.remove(0);
                head = Some(t);
                head_eol = e;
            }
        }
        if !is_last && !ends_newline && !segs.is_empty() {
            // 末段还没写完（普通跨块行；它会不会变成巨行段，由下一块到达时定）
            tail = segs.pop().map(|(t, off, _)| (t, off));
        }
        self.prev_ends_newline = ends_newline;
        self.prev_is_segment = false;
        rows.extend(segs.into_iter().map(|(t, off, eol)| Row::at(t, at(off), eol)));
        let tail_open = tail.is_some();
        let tail_origin = tail.as_ref().map(|(_t, off)| at(*off)).unwrap_or(0);
        Ok(BlockRead {
            index,
            rows,
            head,
            head_eol,
            tail: tail.map(|(t, _off)| t),
            tail_origin,
            head_origin: at0,
            bytes: len,
            phase_known,
            is_segment: false,
            tail_open,
            overlap,
        })
    }
}

/// **就地判 GBK 块首相位**：块首是字符边界（0），还是上一个字的尾字节（1）。
///
/// ## 为什么能就地判
///
/// GBK 的尾字节范围 `0x40..=0xFE`，所以 **`< 0x40` 的字节永远不可能当尾字节**——
/// ASCII 标点、空格、换行（`0x20`/`0x2C`/`0x0A`…）都在这一类。它们在块里出现的位置
/// 就是"硬锚点"：任何一条把锚点当尾字节的解析都**矛盾**，直接排除。
///
/// 于是判法不是"猜"，是**两种假设各走一遍，用约束排除错的**：
/// - 假设 A：块首是边界；
/// - 假设 B：块首是尾字节（跳过 1 字节再走）。
///
/// 走的过程中若"该吃尾字节却遇到 `< 0x40`"或"尾字节非法"→ 该假设不成立。
///
/// ## 什么时候判不出来
///
/// 整块**一个 ASCII 都没有**（纯汉字、无标点无换行）且两种假设都不矛盾 → `None`。
/// 这时才需要顺序扫描给的 `ScanResult.lead`。**单字节编码（ASCII/Latin-1）不存在
/// 这个问题**，所以这个函数只对 `Detected::Ansi` 有意义。
pub fn gbk_lead_of(block: &[u8]) -> Option<u8> {
    /// 从 `start` 开始能不能自洽地解析下去。
    fn consistent(block: &[u8], start: usize) -> bool {
        let mut k = start;
        while k < block.len() {
            let b = block[k];
            if b == 0xFF {
                // GBK 里 0xFF 既不合法也不会出现——出现即矛盾（文件坏了或不是 GBK）
                return false;
            }
            if b < 0x81 {
                // ASCII 与控制字符：只可能是独立字符。
                //
                // ⚠ 注意 `0x40..=0x7E` 这一段**单独看是两头都不确定的**：
                // 它既可以是独立的 ASCII（`@A-Z[\]^_`a-z{|}~`），
                // 也可以是一个双字节字的**尾字节**。所以"尾字节当锚点"只有在
                // **跟着一个引导字节**时才成立——本函数的成对消费正是这么用的：
                // 引导字节 + 合法尾字节 = 吃掉两字节，两侧都是已知的边界。
                k += 1;
            } else {
                match block.get(k + 1) {
                    // 引导字节后面必须是合法尾字节（0x40..=0xFE，`0x7F` 除外）
                    Some(&t) if (0x40..=0xFE).contains(&t) && t != 0x7F => k += 2,
                    Some(_) => return false,
                    // 到块尾了，这一对跨块——不构成矛盾
                    None => return true,
                }
            }
        }
        true
    }

    if block.is_empty() {
        return Some(0);
    }
    // 块首本身就是 ASCII → 必然是边界
    if block[0] < 0x40 {
        return Some(0);
    }
    let a = consistent(block, 0);
    let b = block.len() > 1 && consistent(block, 1);
    match (a, b) {
        (true, false) => Some(0),
        (false, true) => Some(1),
        _ => None, // 都成立（纯汉字块）或都不成立（文件坏了）
    }
}

/// 扫描结果：每块的行数 + **每块起点的字符相位**。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanResult {
    /// 每块几行（数的是行尾个数）。
    pub rows: Vec<usize>,
    /// 每块起点前，有几个字节属于**上一个字**（0 = 正好在字符边界）。
    ///
    /// 跳读时把这几个字节补进来，块内解码就从字符边界开始——**块网格不动**
    /// （仍是 `N × 块大小`），只是多读那几个字节。实测过反面：
    /// 退到"最近换行"会让块起点漂移，块号就不再由位置决定（跳转与地址全乱），
    /// 而且整块无换行时根本没有换行可退。
    pub lead: Vec<u8>,
}

/// 字符对齐状态机：顺序走字节，随时能回答"当前字吃了几个字节"。
///
/// 三种编码的"字"不一样长，分开走：
/// - UTF-8：靠首字节声明长度（1~4）；
/// - UTF-16：单元 2 字节，代理对 4 字节；
/// - GBK：首字节 0x81..=0xFE → 双字节（**必须顺序判**，尾字节与引导字节区间重叠）。
struct CharAlign {
    enc: Detected,
    /// 当前字已经吃了几个字节（0 = 站在字符边界上）。
    taken: u8,
    /// 当前字总共几字节（0 = 还不知道/不需要）。
    need: u8,
}

impl CharAlign {
    fn new(enc: Detected) -> Self {
        Self {
            enc,
            taken: 0,
            need: 0,
        }
    }

    /// 站在块起点时，上一个字已经吃掉了几个字节（要补读的数量）。
    fn consumed_in_char(&self) -> u8 {
        if self.taken > 0 && self.taken < self.need {
            self.taken
        } else {
            0
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            match self.enc {
                Detected::Utf8 | Detected::Utf8Bom => {
                    if self.taken == 0 {
                        self.need = match b {
                            0x00..=0x7F => 1,
                            0xC0..=0xDF => 2,
                            0xE0..=0xEF => 3,
                            _ => 4,
                        };
                        self.taken = 1;
                    } else {
                        self.taken += 1;
                    }
                }
                Detected::Utf16Le | Detected::Utf16LeNoBom | Detected::Utf16Be
                | Detected::Utf16BeNoBom => {
                    // 单元 2 字节；高代理再要 2 字节
                    if self.taken == 0 {
                        self.need = 2;
                        self.taken = 1;
                    } else if self.taken < self.need {
                        self.taken += 1;
                    } else {
                        // 看这个单元是不是高代理（需要再吃一个单元）
                        self.taken = 1;
                        self.need = 2;
                    }
                }
                Detected::Ansi => {
                    if self.taken == 0 {
                        if (0x81..=0xFE).contains(&b) {
                            self.need = 2;
                            self.taken = 1;
                        } else {
                            self.need = 1;
                            self.taken = 1;
                        }
                    } else {
                        self.taken += 1;
                    }
                }
            }
            if self.taken >= self.need {
                self.taken = 0;
                self.need = 0;
            }
        }
    }
}

/// **只数行**：按块统计每块几行（后台静默扫描的本体）。
///
/// ## 为什么不能解码
///
/// 扫描要在用户读第一块的同时跑完，1 GB 也就 0.5~1 s。一旦解码成 `String`，
/// 成本翻几倍还会把整篇搬进内存。所以只做一件事：**数行尾**（LF 与孤立 CR）。
///
/// ## 归属规则必须与 `RowWindow` 一字不差
///
/// 一块贡献的行数 = **块内完整行数**（末尾那一截若没有行尾就不算，它属于下一块）。
/// 也就是"数出几个行尾就是几行"——与窗口里"`rows + 有首毛刺`"是同一条规则的
/// 两个写法，测试里把两者钉在一起。
///
/// ## 已知的边界处理
///
/// - CRLF 被块边界劈开（本块以 CR 结尾、下一块以 LF 开头）：那个 CR 算一个行尾，
///   下一块开头的 LF **不重复算**（否则每块边界多一行）。
/// - 空块算 0 行。
pub fn scan_rows_per_block(
    path: &str,
    block_bytes: u64,
    enc: Detected,
) -> Result<ScanResult, LoadError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
    let total = file
        .metadata()
        .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?
        .len();
    if total == 0 || block_bytes == 0 {
        return Ok(ScanResult::default());
    }
    let blocks = total.div_ceil(block_bytes) as usize;
    let mut rows = Vec::with_capacity(blocks);
    let mut lead = Vec::with_capacity(blocks);
    let mut buf = vec![0u8; block_bytes as usize];
    // 上一块是否留了一个 CR（与本块开头的 LF 是同一个行尾）
    let mut prev_cr = false;
    // **字符相位**：走到这一块起点时，当前这个字已经被吃掉了几个字节。
    // 顺序扫描是唯一能知道它的地方——GBK 的尾字节与引导字节区间重叠，
    // 单看"前一个字节"在数学上判不出来。
    let mut align = CharAlign::new(enc);
    for i in 0..blocks {
        let start = i as u64 * block_bytes;
        let len = block_bytes.min(total - start) as usize;
        file.seek(SeekFrom::Start(start))
            .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
        file.read_exact(&mut buf[..len])
            .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
        let chunk = &buf[..len];
        lead.push(align.consumed_in_char());

        let mut eols = 0usize;
        let mut k = 0usize;
        // 本块开头若是 LF 且上一块以 CR 结尾：那是同一个行尾，跳过
        if prev_cr && chunk.first() == Some(&b'\n') {
            k = 1;
        }
        while k < chunk.len() {
            match chunk[k] {
                b'\r' => {
                    eols += 1;
                    k += if chunk.get(k + 1) == Some(&b'\n') { 2 } else { 1 };
                }
                b'\n' => {
                    eols += 1;
                    k += 1;
                }
                _ => k += 1,
            }
        }
        // **把这一块的字节喂给相位状态机**（少了这句，lead 会全是 0——
        // 实测就是漏了这一句，扫描报 0、就地判报 1，两个数对不上）。
        align.feed(chunk);
        // 数出几个行尾就是几行：末尾没行尾的那一截属于下一块，本来就没被数进去。
        rows.push(eols);
        prev_cr = chunk.last() == Some(&b'\r');
    }
    Ok(ScanResult { rows, lead })
}

/// **滚动驱动加载**：把窗口推进到"至少读到第 `target_row` 行"。
///
/// 这就是"用户往下滚 → 读新块"的机制本体：视口报出它要显示到第几行，
/// 这里一路读块并 `accept`；`RowWindow` 自己按容量驱逐，所以驻留不会涨。
///
/// 返回**新读了几块**（0 = 目标行已经在窗口里，不用读盘）。
///
/// ## 为什么是"顺序推进"而不是"直接读第 N 块"
///
/// 块号由位置决定，理论上能直接算出目标块；但**跳读会破坏编码接续**
/// （`carry` 依赖上一块的字节）与毛刺配对（跨块半行要知道前一块）。
/// 所以顺序推进是唯一"不重算接续"的做法；真正的随机拖动（s105）要靠
/// **扫描网格**（`scan::ScanGrid`）反推块号，并接受"接续从块首重新对"的代价。
pub fn advance_to_row(
    reader: &mut BlockReader,
    window: &mut pc_core::window::RowWindow,
    // 游标跟着一起填：**每块几行、末尾是否敞着**只有读块的人知道。
    // 让调用方事后从窗口反推不行——`tail_open` 不在窗口里（它在毛刺池/读取器那一侧）。
    cursor: &mut pc_core::cursor::Cursor,
    target_row: usize,
) -> Result<usize, LoadError> {
    let mut read = 0usize;
    while window.read_rows() <= target_row {
        let next = window.resident_block_ids().last().copied().unwrap_or(0);
        // 下一块 = 已经读到过的最大块号 + 1（窗口驱逐过也没关系：块号在块表里）
        let next = if window.census_of(next).is_some() {
            next + 1
        } else {
            0
        };
        if next >= reader.block_count() {
            break; // 到文件尾
        }
        let b = reader.read(next)?;
        // 行数用**窗口的块表**（它已经把跨块行算进它结束的那一块），
        // 不在读取器里另数一遍——两份账迟早不一致。记账在 `accept_read` 里。
        accept_read(window, b, cursor);
        read += 1;
    }
    Ok(read)
}

/// 块起点 `s` 是否落在某个多字节字符中间；是则返回该字符的起点下标。
///
/// `None` = `s` 本身就是字符边界（不用回退）。
///
/// 三种编码各有判法，**必须分开**——用 UTF-8 的规则去判 GBK 会把好字节当续字节，
/// 结果是把一个完整的双字节字拆开，症状是"跳转后第一行开头少半个字"。
fn char_start_in(buf: &[u8], s: usize, enc: Detected) -> Option<usize> {
    if s == 0 || s >= buf.len() {
        return None;
    }
    match enc {
        Detected::Utf8 | Detected::Utf8Bom => {
            // 续字节 `10xxxxxx` → 往前找引导字节
            if buf[s] & 0xC0 != 0x80 {
                return None;
            }
            let mut k = s;
            while k > 0 && buf[k] & 0xC0 == 0x80 {
                k -= 1;
            }
            let need = match buf[k] {
                0x00..=0x7F => 1,
                0xC0..=0xDF => 2,
                0xE0..=0xEF => 3,
                _ => 4,
            };
            (k + need > s).then_some(k)
        }
        Detected::Utf16Le | Detected::Utf16LeNoBom => utf16_char_start(buf, s, true),
        Detected::Utf16Be | Detected::Utf16BeNoBom => utf16_char_start(buf, s, false),
        Detected::Ansi => {
            // **GBK 不在这里猜**：尾字节 0x40..=0xFE 与引导字节 0x81..=0xFE 重叠，
            // "前一字节像引导字节"证明不了什么——它可能只是上一个字的尾巴。
            // 猜错的后果是整块每个双字节错位（隐形）。相位只能由**顺序扫描**给出
            // （见 `ScanResult.lead` / `read_at_with_lead`）。
            None
        }
    }
}

/// UTF-16：块起点必须是 2 的倍数；若上一单元是高代理，再退 2。
fn utf16_char_start(buf: &[u8], s: usize, le: bool) -> Option<usize> {
    // 起点落在奇数位 → 它属于前一个单元
    let mut start = if s % 2 == 1 { s - 1 } else { s };
    if start >= 2 {
        let (a, b) = (buf[start - 2], buf[start - 1]);
        let unit = if le {
            u16::from_le_bytes([a, b])
        } else {
            u16::from_be_bytes([a, b])
        };
        // 高代理（D800..DBFF）说明这个字需要后半个单元 → 起点应当是它
        if (0xD800..=0xDBFF).contains(&unit) {
            start -= 2;
        }
    }
    (start < s).then_some(start)
}

/// 按 `\r\n` / `\n` / `\r` 切行，**丢掉行尾**，只留内容。
///
/// 末尾若没有行尾，最后一段就是"没写完的行"（由调用方决定当毛刺还是当真行）。
/// 切行，并给出每行**行首在本段文本里的字节偏移**（UTF-8 下等于文件字节）。
///
/// 与 [`split_lines`] 同一套切法，只是多带一个偏移——`Row.origin` 用它。
fn split_lines_with_offsets(text: &str) -> Vec<(String, usize, pc_core::eol::Eol)> {
    use pc_core::eol::Eol;
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    // **与 `split_lines` 同构**：`\r`、`\r\n`、`\n` 都算行尾。
    // 只认 `\n` 会让"老 Mac 换行"的文件少切一刀——块保存就对不上了（`s115` 抓过）。
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                let crlf = bytes.get(i + 1) == Some(&b'\n');
                out.push((text[start..i].to_string(), start, if crlf { Eol::CrLf } else { Eol::Cr }));
                i += if crlf { 2 } else { 1 };
                start = i;
            }
            b'\n' => {
                out.push((text[start..i].to_string(), start, Eol::Lf));
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < text.len() {
        // 最后一行没有行尾。
        out.push((text[start..].to_string(), start, Eol::None));
    }
    out
}

fn split_lines(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                out.push(text[start..i].to_string());
                i += if bytes.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
                start = i;
            }
            b'\n' => {
                out.push(text[start..i].to_string());
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < text.len() {
        out.push(text[start..].to_string());
    }
    out
}

/// 只收**后面确实有行尾**的段——末尾那一截没写完的不算。
///
/// 与 [`split_lines`] 的差别只在最后一行：对齐上下文要的是"块首那一行**前面**有什么"，
/// 块首那行的前半截属于正文（它由这一块自己交出去），混进上下文会让同一段文字
/// 既当上下文又当正文，比较时那一行的差异会被算两遍。
fn complete_lines(text: &str) -> Vec<String> {
    let mut v = split_lines(text);
    if !text.is_empty() && !text.ends_with('\n') && !text.ends_with('\r') {
        v.pop();
    }
    v
}

/// 窗口第一个字节是不是**上一个字的尾字节**（GBK 相位）。
///
/// GBK 的尾字节与引导字节区间重叠，单看前一字节判不出来；这里用的是同一条
/// "两种假设各走一遍、用约束排除"的判法（[`gbk_lead_of`]）。判不出来（纯汉字块）
/// 就按 0 处理——那一段文字会错位，但它只是上下文，行边界（`0x0A` 永远是行尾）
/// 不受影响。
fn starts_on_tail_byte(buf: &[u8]) -> bool {
    matches!(gbk_lead_of(buf), Some(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn texts(b: &BlockRead) -> Vec<String> {
        b.rows.iter().map(|r| r.text.clone()).collect()
    }

    fn tmp(name: &str, bytes: &[u8]) -> String {
        // 放系统临时目录，不依赖仓库绝对路径（公开仓库/换机器都能跑）。
        let p = std::env::temp_dir()
            .join(format!("pc_blk_{}_{name}", std::process::id()))
            .to_string_lossy()
            .to_string();
        let mut f = File::create(&p).expect("建临时文件");
        f.write_all(bytes).expect("写临时文件");
        p
    }

    /// 小文件一块读完：没有毛刺，行都对。
    #[test]
    fn single_block_has_no_burrs() {
        let p = tmp("one.txt", b"alpha\nbeta\ngamma\n");
        let mut r = BlockReader::open(&p, 5 * 1024 * 1024).expect("打开");
        assert_eq!(r.block_count(), 1);
        let b = r.read(0).expect("读块");
        assert_eq!(texts(&b), ["alpha", "beta", "gamma"]);
        assert_eq!(b.head, None);
        assert_eq!(b.tail, None);
        let _ = std::fs::remove_file(&p);
    }

    /// 块边界劈开一个汉字：两块拼起来还是原来的字（编码接续）。
    #[test]
    fn utf8_char_split_across_blocks() {
        // "中" = E4 B8 AD（3 字节）。块大小设 4：第一块 = "中"[0..3] + "b"，会劈开 "文"
        let p = tmp("utf8.txt", "中文\n".as_bytes());
        let mut r = BlockReader::open(&p, 4).expect("打开");
        let mut text = String::new();
        for i in 0..r.block_count() {
            let b = r.read(i).expect("读块");
            let rows = texts(&b);
            if let Some(h) = b.head {
                text.push_str(&h);
            }
            for l in rows {
                text.push_str(&l);
            }
            if let Some(t) = b.tail {
                text.push_str(&t);
            }
        }
        // 行文本**不含行尾**（行尾是文件属性，写回时按 FileMeta.eol 重建），
        // 所以这里拼出来是"中文"而不是"中文\n"。
        assert_eq!(text, "中文", "劈开的字必须原样拼回来，不许出现替换符");
        let _ = std::fs::remove_file(&p);
    }

    /// CRLF 劈在块边界：**不许多出一个空行**。
    ///
    /// 这条不拼字符串，直接验"各块交出了什么"——拼接是毛刺池的活
    /// （`FringePool` 把 `tail` 与下一块的 `head` 拼成一行）。在这里自己拼，
    /// 会把"拼"和"读"两个错混在一起。
    #[test]
    fn crlf_split_across_blocks_is_one_eol() {
        // "a\r\nb\r\n"，块大小 2：块 0 = "a\r"，块 1 = "\nb"，块 2 = "\r\n"
        let p = tmp("crlf.txt", b"a\r\nb\r\n");
        let mut r = BlockReader::open(&p, 2).expect("打开");
        let b0 = r.read(0).expect("块 0");
        assert_eq!(texts(&b0), ["a"], "块 0 的 \\r 已经结掉这一行");
        assert_eq!(b0.tail, None, "块 0 没有半句");

        let b1 = r.read(1).expect("块 1");
        assert_eq!(texts(&b1), Vec::<String>::new(), "整块都在一行中间");
        assert_eq!(b1.tail.as_deref(), Some("b"), "块 1 交出半句 b");
        assert_eq!(b1.head, None, "块 0 结尾是完整行，所以块 1 没有接续头");

        let b2 = r.read(2).expect("块 2");
        assert_eq!(b2.head.as_deref(), Some(""), "块 2 开头就是 b 那行的行尾");
        assert_eq!(texts(&b2), Vec::<String>::new(), "行尾之后没有内容");
        assert_eq!(b2.tail, None);

        // 块 1 的尾半句 + 块 2 的首半句 = 一行 "b"（拼是毛刺池的活）
        assert_eq!(
            format!("{}{}", b1.tail.unwrap(), b2.head.unwrap()),
            "b",
            "拼起来就是 b，不能多出空行"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// 跨块的半行：块 0 尾是半句，块 1 首也是半句（两块各交出一段）。
    #[test]
    fn both_sides_report_burrs() {
        let p = tmp("burr.txt", b"aaaaaaaaaaaa\nbbbb\ncccc\n");
        // 块大小 8 → 第一块 "aaaaaaaa" 是巨行段；第二块首 "aaaa" 是它的续段。
        let mut r = BlockReader::open(&p, 8).expect("打开");
        let b0 = r.read(0).expect("读块 0");
        assert!(b0.is_segment, "块 0 是巨行段");
        assert_eq!(b0.tail, None, "巨行段不交毛刺");
        assert_eq!(texts(&b0), ["aaaaaaaa"]);
        let b1 = r.read(1).expect("读块 1");
        assert_eq!(b1.head, None, "续段不进毛刺池");
        assert_eq!(texts(&b1), ["aaaa"], "续段自己成一行");
        assert_eq!(b1.tail.as_deref(), Some("bbb"), "块尾未写完的半句照旧是尾毛刺");
        let _ = std::fs::remove_file(&p);
    }

    /// **拼接行要带行首偏移**（2026-12-07）：跨块行的行首在**上一块**里，
    /// 这个偏移只能由尾毛刺带过来；不带就落到 `0`（"未知"），
    /// 地址/百分比对块首行会指向文件头。
    #[test]
    fn stitched_row_keeps_the_line_start_offset() {
        // 块 16：块 0 = "aaaaaaaaaaaa\nbbb"（尾毛刺 "bbb" 从第 13 字节起），
        // 块 1 = "b\n"（头毛刺 "b"）。两截在窗口里拼成 "bbbb" 落到块 1 首行。
        let p = tmp("origin.txt", b"aaaaaaaaaaaa\nbbbb\n");
        let mut r = BlockReader::open(&p, 16).expect("打开");
        let mut win = pc_core::window::RowWindow::new(4);
        let mut cur = pc_core::cursor::Cursor::new(4);
        let b0 = r.read(0).expect("块 0");
        let tail_origin = b0.tail_origin;
        assert_eq!(tail_origin, 13, "块 0 的尾半句从文件第 13 字节开始");
        accept_read(&mut win, b0, &mut cur);
        let b1 = r.read(1).expect("块 1");
        accept_read(&mut win, b1, &mut cur);
        let rows = win.lines_of(1).expect("块 1 的行");
        assert_eq!(rows[0].text, "bbbb", "跨块行拼成完整一行");
        assert_eq!(
            rows[0].origin, tail_origin,
            "行首偏移要跟着拼接行一起落到块 1 的首行（以前恒为 0）"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// **端到端行数账**：6000 行文本按 4096 字节分块读进窗口，
    /// `read_rows` 必须正好 6000，且驻留远小于它。
    ///
    /// 这条替掉"在界面里看 dump 猜哪里少了行"：`s90` 报 5888（少 112），
    /// 这里能稳定复现。
    ///
    /// 根因（2026-11-19 定位）：窗口按 `BlockEdges` 又裁了一次首/尾行——读取器
    /// 交出的 `rows` **本来就不含毛刺**，再裁就是白扔一条真行（每块一行）。
    /// 合同因此定死：`Block.rows` 只放完整行，毛刺只走 `edges`。
    #[test]
    fn window_counts_every_line_of_a_multiblock_file() {
        let mut src = String::new();
        for i in 0..6000 {
            src.push_str(&format!("第{i}行 内容填充填充填充填充\n"));
        }
        let p = tmp("census.txt", src.as_bytes());
        let mut r = BlockReader::open(&p, 4096).expect("打开");
        let blocks = r.block_count();
        let mut w = pc_core::window::RowWindow::new(3);
        let mut read_total = 0usize;
        for i in 0..blocks {
            let b = r.read(i).expect("读块");
            // 先核对**读取器**自己交出的量：每块 = 完整行 + 首毛刺 + 尾毛刺
            // （边界的行会被两块各交一次，所以总和略大于 6000）
            read_total += b.rows.len()
                + usize::from(b.head.is_some())
                + usize::from(b.tail.is_some());
            let _ = w.accept(
                pc_core::window::Block {
                    index: b.index,
                    rows: std::rc::Rc::new(b.rows),
                    overlap: b.overlap,
                },
                pc_core::fringe::BlockEdges::new(b.index, b.head, b.tail),
            );
        }
        assert_eq!(
            w.read_rows(),
            6000,
            "块数 {blocks}：`read_rows` 少了 {} 行",
            6000usize.saturating_sub(w.read_rows())
        );
        assert!(w.resident_rows() < w.read_rows() / 4, "驻留应当远小于累计");
        assert_eq!(w.resident_blocks(), 3, "驻留封顶 3 块");
        let _ = std::fs::remove_file(&p);
    }

    /// **滚动驱动**：推进到第 N 行，只读需要的那几块，驻留不涨。
    #[test]
    fn advancing_reads_only_what_is_needed() {
        let mut src = String::new();
        for i in 0..3000 {
            src.push_str(&format!("第{i}行 abcdefghijklmnop\n"));
        }
        let p = tmp("adv.txt", src.as_bytes());
        let mut r = BlockReader::open(&p, 4096).expect("打开");
        let mut w = pc_core::window::RowWindow::new(3);
        // 先读第一块上屏
        let b = r.read(0).expect("读块 0");
        w.accept(
            pc_core::window::Block {
                index: b.index,
                rows: std::rc::Rc::new(b.rows),
                overlap: b.overlap,
            },
            pc_core::fringe::BlockEdges::new(b.index, b.head, b.tail),
        );
        let after_first = w.read_rows();
        assert!(after_first > 0 && after_first < 3000);

        // 滚到第 2000 行：只该读"到第 2000 行"所需的块
        let mut c = pc_core::cursor::Cursor::new(r.block_count());
        let read = advance_to_row(&mut r, &mut w, &mut c, 2000).expect("推进");
        assert!(read > 0, "应当读了新块");
        assert!(w.read_rows() > 2000, "推进后应当覆盖第 2000 行");
        assert_eq!(w.resident_blocks(), 3, "驻留仍封顶 3 块");
        assert!(
            w.resident_rows() < w.read_rows() / 2,
            "驻留 = {}，累计 = {}：驻留必须远小于累计",
            w.resident_rows(),
            w.read_rows()
        );

        // 已在窗口内 → 不该再读盘
        let mut c = pc_core::cursor::Cursor::new(r.block_count());
        assert_eq!(advance_to_row(&mut r, &mut w, &mut c, 10).expect("推进"), 0);
        let _ = std::fs::remove_file(&p);
    }

    /// **中英混排的 HTML**：`<`/`>`/`=`/引号都是 `0x3C`/`0x3E`/`0x3D`/`0x22`，
    /// 全落 `0x00~0x3F` → 都是硬锚点，判相位毫无压力。
    #[test]
    fn gbk_phase_is_decided_by_html_angle_brackets() {
        let line = "<td class=\"x\">中文</td>";
        let text = line.repeat(400);
        let bytes = crate::text_load::encode(&text, Detected::Ansi, Some(936))
            .unwrap_or_else(|_| text.as_bytes().to_vec());
        let p = tmp("gbk_html.txt", &bytes);
        let mut r = BlockReader::open(&p, 37).expect("打开"); // 奇数块，必然错位
        if !matches!(r.encoding(), Detected::Ansi) {
            let _ = std::fs::remove_file(&p);
            return;
        }
        let blocks = r.block_count();
        let scan = scan_rows_per_block(&p, 37, Detected::Ansi).expect("扫描");
        let mut decided = 0;
        for i in 0..blocks {
            use std::io::{Read as _, Seek as _, SeekFrom as _};
            let mut buf = vec![0u8; 37];
            let mut f = std::fs::File::open(&p).expect("开");
            f.seek(SeekFrom::Start(i as u64 * 37)).expect("定位");
            let n = f.read(&mut buf).expect("读");
            buf.truncate(n);
            if let Some(k) = super::gbk_lead_of(&buf) {
                decided += 1;
                assert_eq!(k, scan.lead[i], "块 {i}：就地判 {k}，扫描判 {}", scan.lead[i]);
            }
        }
        assert_eq!(decided, blocks, "HTML 每个块都含硬锚点，不该有判不出来的");
        let _ = std::fs::remove_file(&p);
    }

    /// 纯汉字块：就地判不出来，`read_at` 必须**标记为不确定**而不是假装 0。
    #[test]
    fn undecidable_block_is_flagged_not_assumed() {
        let text = "中文测试".repeat(2000); // 无标点、无换行、无 ASCII
        let bytes = crate::text_load::encode(&text, Detected::Ansi, Some(936))
            .unwrap_or_else(|_| text.as_bytes().to_vec());
        let p = tmp("gbk_pure.txt", &bytes);
        let mut r = BlockReader::open(&p, 64).expect("打开");
        if !matches!(r.encoding(), Detected::Ansi) {
            let _ = std::fs::remove_file(&p);
            return;
        }
        // 找一个相位非边界的块（前一块尾部劈开了字）
        let mut flagged = false;
        for i in 1..r.block_count().min(10) {
            let b = r.read_at(i).expect("跳读");
            if !b.phase_known {
                flagged = true;
            }
        }
        assert!(
            flagged,
            "纯汉字块判不出相位时应当 `phase_known = false`，而不是静默按 0 解"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// **就地判相位**：块里有标点/空格就够，不必等扫描。
    /// 这条对应"双字节文字有断句标识"那个观察——`< 0x40` 的字节永远不可能是尾字节。
    #[test]
    fn gbk_phase_is_decided_by_punctuation_alone() {
        // 一行"中文，测试 "（逗号和空格都是 ASCII），拼很多遍——**没有换行**
        let line = "中文，测试 ";
        let text = line.repeat(600);
        let bytes = crate::text_load::encode(&text, Detected::Ansi, Some(936))
            .unwrap_or_else(|_| text.as_bytes().to_vec());
        let p = tmp("gbk_punct.txt", &bytes);
        let mut r = BlockReader::open(&p, 32).expect("打开");
        if !matches!(r.encoding(), Detected::Ansi) {
            let _ = std::fs::remove_file(&p);
            return;
        }
        let blocks = r.block_count();
        let scan = scan_rows_per_block(&p, 32, Detected::Ansi).expect("扫描");
        let mut decided = 0;
        for i in 0..blocks {
            // 就地判：只读这一块
            let mut buf = vec![0u8; 32];
            use std::io::{Read as _, Seek as _, SeekFrom as _};
            let mut f = std::fs::File::open(&p).expect("开");
            f.seek(SeekFrom::Start(i as u64 * 32)).expect("定位");
            let n = f.read(&mut buf).expect("读");
            buf.truncate(n);
            if let Some(k) = super::gbk_lead_of(&buf) {
                decided += 1;
                assert_eq!(k, scan.lead[i], "块 {i}：就地判 {k}，扫描判 {}", scan.lead[i]);
            }
        }
        assert!(
            decided * 10 >= blocks * 9,
            "至少九成块应当能就地判出来（有标点），实际 {decided}/{blocks}"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// 纯汉字、无标点无换行的块：就地判不出来（`None`），只能靠扫描。
    /// **写出来是为了记住这条边界**，不是缺陷。
    #[test]
    fn pure_hanzi_block_is_undecidable_locally() {
        let text = "中文测试".repeat(8); // 64 字节，一个 ASCII 都没有
        let bytes = crate::text_load::encode(&text, Detected::Ansi, Some(936))
            .unwrap_or_else(|_| text.as_bytes().to_vec());
        // 从第 1 个字节开始（双字节中间）看这一段：两种假设都不矛盾
        assert_eq!(
            super::gbk_lead_of(&bytes[1..]),
            None,
            "纯汉字块不该硬判一个答案出来"
        );
    }

    /// **不分行文件**（整篇无换行）：这是"退到最近换行"完全无解的情形。
    /// 相位由扫描给出，跳读补上那半个字，块网格仍是 `N × 块大小`。
    #[test]
    fn jump_reads_a_single_line_gbk_file() {
        // 2000 个"中文测试"拼成**一行**，没有一个换行
        let line: String = "中文测试".repeat(2000);
        let bytes = crate::text_load::encode(&line, Detected::Ansi, Some(936))
            .unwrap_or_else(|_| line.as_bytes().to_vec());
        let p = tmp("oneline_gbk.txt", &bytes);
        let mut r = BlockReader::open(&p, 64).expect("打开");
        if !matches!(r.encoding(), Detected::Ansi) {
            let _ = std::fs::remove_file(&p);
            return;
        }
        let blocks = r.block_count();
        let scan = scan_rows_per_block(&p, 64, Detected::Ansi).expect("扫描");
        assert_eq!(scan.rows.iter().sum::<usize>(), 0, "整篇没有换行");
        assert_eq!(scan.lead.len(), blocks);

        for i in 0..blocks {
            let b = r.read_at_with_lead(i, scan.lead[i]).expect("跳读");
            // **跨度守恒**：块首补了 lead 个字节，块尾就少读同样多，
            // 所以「实际读的字节 + 补的字节」必须等于块大小——不然块会越滚越大，
            // 块号与字节位置的对应就漂了（跳转/地址会算错）。
            if i + 1 < blocks {
                assert_eq!(
                    b.bytes + scan.lead[i] as u64,
                    64,
                    "块 {i} 跨度不是 64：读了 {} + 补了 {}",
                    b.bytes,
                    scan.lead[i]
                );
            }
            let joined: String = b.rows.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("");
            assert!(
                !joined.contains('\u{FFFD}'),
                "块 {i}（lead={}）出现替换符：{joined:?}",
                scan.lead[i]
            );
            assert!(
                joined.chars().all(|c| "中文测试".contains(c)),
                "块 {i}（lead={}）相位错位，解出了不该有的字：{joined:?}",
                scan.lead[i]
            );
        }
        let _ = std::fs::remove_file(&p);
    }

    /// **GBK 跳读不许整块错位**：尾字节与引导字节区间重叠，单看前一字节判不出相位，
    /// 判错的后果是"每个双字节都错位"（隐形）。跳读时退到最近的换行再解。
    #[test]
    fn read_at_keeps_gbk_phase_from_a_line_start() {
        // 造一份 GBK：每行 3 个汉字 + LF。用代码页 936 编码。
        let line = "中文测";
        let mut bytes: Vec<u8> = Vec::new();
        for _ in 0..200 {
            for ch in line.chars() {
                let mut b = [0u8; 8];
                let s = ch.encode_utf8(&mut b);
                let gbk = pc_core_gbk(s);
                bytes.extend_from_slice(&gbk);
            }
            bytes.push(b'\n');
        }
        let p = tmp("jump_gbk.txt", &bytes);
        let mut r = BlockReader::open(&p, 7).expect("打开"); // 奇数块长，必错位
        if !matches!(r.encoding(), Detected::Ansi) {
            // 这台机器上若被认成别的编码，这条用例没有意义，直接跳过
            let _ = std::fs::remove_file(&p);
            return;
        }
        for i in 0..r.block_count() {
            let b = r.read_at(i).expect("跳读");
            let joined: String = b.rows.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("");
            assert!(
                joined.chars().all(|c| line.contains(c) || c == '\u{FFFD}'),
                "块 {i} 解出了不该有的字（相位错位）：{joined:?}"
            );
        }
        let _ = std::fs::remove_file(&p);
    }

    /// 测试用：UTF-8 字符 → GBK 字节（936）。只覆盖本用例需要的汉字。
    fn pc_core_gbk(s: &str) -> Vec<u8> {
        // 直接走平台编码器，避免在测试里另写一张表
        crate::text_load::encode(s, Detected::Ansi, Some(936)).unwrap_or_else(|_| s.as_bytes().to_vec())
    }

    /// **跳读只读那一块**：跳到文件 60% 附近，读盘量与"跳了多远"无关。
    #[test]
    fn read_at_jumps_without_reading_prefix() {
        let mut src = String::new();
        for i in 0..6000 {
            src.push_str(&format!("第{i}行 内容填充填充填充填充\n"));
        }
        let p = tmp("jump.txt", src.as_bytes());
        let mut r = BlockReader::open(&p, 4096).expect("打开");
        let blocks = r.block_count();
        assert!(blocks > 10, "夹具应当有多块，实际 {blocks}");

        // 直接跳到最后一块的 60% 处
        let target = (blocks as f64 * 0.6) as usize;
        let b = r.read_at(target).expect("跳读");
        assert_eq!(b.index, target);
        assert!(!b.rows.is_empty(), "跳过去必须拿到行");
        assert_eq!(b.bytes, 4096.min(r.total_bytes() - target as u64 * 4096));

        // 内容要对得上：这块的第一行应当落在"第 N 行"附近，而不是第 0 行
        let first = b.rows.first().map(|r| r.text.clone()).unwrap_or_default();
        assert!(
            !first.starts_with("第0行"),
            "跳读到 60% 却拿到了开头：{first}"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// **跳读劈开汉字**：不许出现替换符。块起点落在 3 字节字的中间时，
    /// 读取层要退到那个字的起点（不是丢给毛刺池——池里是文本，表达不了半个字节）。
    #[test]
    fn read_at_does_not_split_a_character() {
        // 每行 "中中中中中\n" = 16 字节；块 16 会让起点落在字中间（16 % 3 != 0）
        let mut src = String::new();
        for _ in 0..200 {
            src.push_str("中中中中中\n");
        }
        let p = tmp("jump_char.txt", src.as_bytes());
        let mut r = BlockReader::open(&p, 16).expect("打开");
        let blocks = r.block_count();
        // 逐块跳读：任何一块都不许出现替换符，也不许出现"半个字"
        for i in 0..blocks {
            let b = r.read_at(i).expect("跳读");
            let joined: String = b.rows.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("|");
            assert!(!joined.contains('\u{FFFD}'), "块 {i} 出现替换符：{joined:?}");
            assert!(
                joined.chars().all(|c| c == '中' || c == '|'),
                "块 {i} 出现了不是汉字的字符：{joined:?}"
            );
        }
        let _ = std::fs::remove_file(&p);
    }

    /// UTF-16LE：起点落在奇数字节时也要退到 2 字节对齐。
    #[test]
    fn read_at_aligns_utf16_units() {
        let mut bytes = vec![0xFF, 0xFE];
        for _ in 0..100 {
            for u in "中文\n".encode_utf16() {
                bytes.extend_from_slice(&u.to_le_bytes());
            }
        }
        let p = tmp("jump_u16.txt", &bytes);
        let mut r = BlockReader::open(&p, 7).expect("打开"); // 奇数块长，必然错位
        assert_eq!(r.encoding(), Detected::Utf16Le);
        for i in 0..r.block_count() {
            let b = r.read_at(i).expect("跳读");
            let joined: String = b.rows.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("");
            assert!(!joined.contains('\u{FFFD}'), "块 {i} 出现替换符：{joined:?}");
        }
        let _ = std::fs::remove_file(&p);
    }

    /// **扫描与窗口必须同一套账**：按块数出来的行数，加起来要等于窗口读完的
    /// `read_rows`。两处不一致的症状是"滚动条长度 ≠ 最后一行编号"，各自都自洽。
    #[test]
    fn scan_matches_window_row_count() {
        let mut src = String::new();
        for i in 0..6000 {
            src.push_str(&format!("第{i}行 内容填充填充填充填充\n"));
        }
        let p = tmp("scan.txt", src.as_bytes());

        // ① 扫描（只数行尾，不解码）
        let scan = scan_rows_per_block(&p, 4096, Detected::Utf8).expect("扫描");
        let scanned: usize = scan.rows.iter().sum();
        let per_block = &scan.rows;
        assert_eq!(scanned, 6000, "扫描总数应当是 6000 行（块数 {}）", per_block.len());

        // ② 窗口（逐块读、毛刺配对）
        let mut r = BlockReader::open(&p, 4096).expect("打开");
        let blocks = r.block_count();
        let mut w = pc_core::window::RowWindow::new(3);
        for i in 0..blocks {
            let b = r.read(i).expect("读块");
            w.accept(
                pc_core::window::Block {
                    index: b.index,
                    rows: std::rc::Rc::new(b.rows),
                    overlap: b.overlap,
                },
                pc_core::fringe::BlockEdges::new(b.index, b.head, b.tail),
            );
        }
        assert_eq!(
            w.read_rows(),
            scanned,
            "窗口读完 {} 行，扫描说 {} 行——两处规则不一致",
            w.read_rows(),
            scanned
        );
        let _ = std::fs::remove_file(&p);
    }

    /// CRLF 劈在块边界：扫描不许把那个 LF 再算一行。
    #[test]
    fn scan_does_not_double_count_split_crlf() {
        // "a\r\nb\r\n"，块 2 → 块 0 = "a\r"，块 1 = "\nb"，块 2 = "\r\n"
        let p = tmp("scan_crlf.txt", b"a\r\nb\r\n");
        let per = scan_rows_per_block(&p, 2, Detected::Utf8).expect("扫描");
        assert_eq!(per.rows.iter().sum::<usize>(), 2, "两行，不是三行：{per:?}");
        let _ = std::fs::remove_file(&p);
    }

    /// UTF-16LE：奇数字节劈开时也要接得住。
    #[test]
    fn utf16_odd_byte_split() {        // BOM + "中文\n"；块大小 5 → 第一块是 BOM(2) + "中"(2) + 1 字节（劈开 "文"）
        let mut bytes = vec![0xFF, 0xFE];
        for u in "中文\n".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let p = tmp("u16.txt", &bytes);
        let mut r = BlockReader::open(&p, 5).expect("打开");
        assert_eq!(r.encoding(), Detected::Utf16Le);
        let mut text = String::new();
        for i in 0..r.block_count() {
            let b = r.read(i).expect("读块");
            let rows = texts(&b);
            if let Some(h) = b.head {
                text.push_str(&h);
            }
            for l in rows {
                text.push_str(&l);
            }
            if let Some(t) = b.tail {
                text.push_str(&t);
            }
        }
        assert_eq!(text, "中文", "UTF-16 劈开的字也要原样拼回来");
        let _ = std::fs::remove_file(&p);
    }

    // ---------------------------------------------------------------- 对齐上下文

    /// 重叠区取的是**块前那 512 行**，最后一条紧挨块首，而且**不动正文**。
    ///
    /// 三件事一起验，因为它们错起来的症状完全不同：取错位置 → 对齐拿假前驱；
    /// 行数不对 → 吸收不了 Δ；动了正文 → 滚动条变长、行号整体偏。
    #[test]
    fn overlap_takes_the_512_rows_right_before_the_block() {
        // 4000 行 × 约 57 字节 ≈ 228 KB → 64 KB 的块有 3 个整块
        let mut src = String::new();
        for i in 0..4000 {
            src.push_str(&format!("第{i}行 填充填充填充填充填充填充填充填充\n"));
        }
        let p = tmp("overlap_take.txt", src.as_bytes());
        // 块取 64 KB：4 KB 的块前面只有一千多字节，放不下 512 行（那是"文件头到了"，
        // 不是"重叠坏了"）。
        let mut r = BlockReader::open(&p, 64 * 1024).expect("打开");
        let b0 = r.read(0).expect("块 0");
        let b1 = r.read(1).expect("块 1");

        assert_eq!(
            b1.overlap.stop,
            pc_core::window::OverlapStop::Rows,
            "块 1 前面够 512 行，应当凑满"
        );
        assert_eq!(b1.overlap.len(), OVERLAP_ROWS);
        // 最后一条 = 块 0 交出的最后一条完整行（块 0 的尾毛刺不算：它属于块 1）
        let last0 = b0.rows.last().expect("块 0 有行").text.clone();
        assert_eq!(
            b1.overlap.rows.last().map(|x| x.text.clone()),
            Some(last0),
            "重叠区的最后一条必须紧挨块首"
        );
        // 512 条要**连续**：首尾行号差 511
        let no = |t: &str| -> usize {
            t.trim_start_matches('第')
                .split('行')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(usize::MAX)
        };
        let first = no(&b1.overlap.rows[0].text);
        let last = no(&b1.overlap.rows[OVERLAP_ROWS - 1].text);
        assert_eq!(last - first, OVERLAP_ROWS - 1, "重叠区里必须一条不缺");
        // **正文不动**：这块交出去的字节数一个都没变（整块 64 KB）
        assert_eq!(b1.bytes, 64 * 1024, "读上下文不许改变这一块的跨度");
        assert_eq!(
            b1.bytes,
            r.total_bytes().saturating_sub(64 * 1024).min(64 * 1024),
            "跨度仍按块网格算"
        );
        assert_eq!(b0.overlap.len(), 0, "块 0 前面没有东西");
        let _ = std::fs::remove_file(&p);
    }

    /// 块 0 没有"前面"：重叠为空，且说清是 `start` 不是 `off`。
    #[test]
    fn block_zero_has_no_overlap() {
        let p = tmp("overlap_zero.txt", b"a\nb\nc\n");
        let mut r = BlockReader::open(&p, 4096).expect("打开");
        let b = r.read(0).expect("读块");
        assert!(b.overlap.is_empty());
        assert_eq!(b.overlap.stop, pc_core::window::OverlapStop::Start);
        let _ = std::fs::remove_file(&p);
    }

    /// 关掉重叠：正文一模一样，只是没有上下文（判据靠这条做对照）。
    #[test]
    fn turning_overlap_off_changes_nothing_but_the_context() {
        let mut src = String::new();
        for i in 0..2000 {
            src.push_str(&format!("第{i}行 填充填充\n"));
        }
        let p = tmp("overlap_off.txt", src.as_bytes());

        let mut on = BlockReader::open(&p, 4096).expect("打开");
        let mut off = BlockReader::open(&p, 4096).expect("打开");
        off.set_overlap_rows(0);
        for i in 0..4 {
            let a = on.read(i).expect("读块");
            let b = off.read(i).expect("读块");
            assert_eq!(texts(&a), texts(&b), "块 {i} 的正文被上下文影响了");
            assert_eq!(a.bytes, b.bytes, "块 {i} 的跨度被上下文影响了");
            assert!(b.overlap.is_empty(), "关掉了还给上下文？");
        }
        let _ = std::fs::remove_file(&p);
    }

    /// **遇巨行停**：块前是一条比窗口还长的行时，不许把它当"上一行"。
    ///
    /// 为什么必须停：巨行的段不是行首，拿它当上下文等于给块首行一个**假前驱**，
    /// 比较层会据此配出一对不该配的行；而且把一条 100 MB 的行读回来当上下文，
    /// 代价本身也不允许。
    #[test]
    fn overlap_stops_at_a_line_longer_than_the_window() {
        // 3 MB 的一行 + 200 行短文；块 1 MB → 块 1、2 整块落在那条长行里
        let mut s = String::new();
        s.push_str(&"x".repeat(3 * 1024 * 1024));
        s.push('\n');
        for i in 0..200 {
            s.push_str(&format!("第{i}行\n"));
        }
        let p = tmp("overlap_long.txt", s.as_bytes());
        let mut r = BlockReader::open(&p, 1024 * 1024).expect("打开");
        let b1 = r.read(1).expect("块 1");
        assert!(
            b1.overlap.is_empty(),
            "块 1 前面全是同一行的中间，拿不到任何完整行：{:?}",
            b1.overlap.stop
        );
        assert_eq!(
            b1.overlap.stop,
            pc_core::window::OverlapStop::LongLine,
            "停在巨行上要和'到文件头'分清"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// 读块 → 交窗口：上下文跟着块进窗口，但**不进正文、不算行数**。
    #[test]
    fn accept_read_hands_the_overlap_to_the_window() {
        let mut src = String::new();
        for i in 0..4000 {
            src.push_str(&format!("第{i}行 填充填充填充填充填充填充填充填充\n"));
        }
        let p = tmp("overlap_window.txt", src.as_bytes());
        let mut r = BlockReader::open(&p, 64 * 1024).expect("打开");
        let mut w = pc_core::window::RowWindow::new(3);
        let mut c = pc_core::cursor::Cursor::new(r.block_count());
        for i in 0..3 {
            let b = r.read(i).expect("读块");
            accept_read(&mut w, b, &mut c);
        }
        let rows = w.read_rows();
        assert_eq!(
            w.overlap_of(2).map(|o| o.len()),
            Some(OVERLAP_ROWS),
            "块 2 的上下文没进窗口"
        );
        assert_eq!(
            w.resident_rows(),
            rows,
            "上下文被算进驻留行了（正文会因此变长）"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// UTF-16：往回读的窗口起点可能是奇数偏移，整窗会反。
    #[test]
    fn overlap_keeps_utf16_alignment() {
        let mut bytes = vec![0xFF, 0xFE];
        for i in 0..2000 {
            for u in format!("第{i}行\n").encode_utf16() {
                bytes.extend_from_slice(&u.to_le_bytes());
            }
        }
        let p = tmp("overlap_u16.txt", &bytes);
        // 4097 是奇数块长：块 1 的起点落在码元中间
        let mut r = BlockReader::open(&p, 4097).expect("打开");
        assert_eq!(r.encoding(), Detected::Utf16Le);
        let b1 = r.read(1).expect("块 1");
        assert!(!b1.overlap.is_empty(), "UTF-16 也该拿到上下文");
        for row in &b1.overlap.rows {
            assert!(
                !row.text.contains('\u{FFFD}'),
                "起点没对齐到码元边界，整窗解出了替换符：{:?}",
                row.text
            );
        }
        let _ = std::fs::remove_file(&p);
    }
}
