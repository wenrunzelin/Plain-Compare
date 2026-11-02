//! 拉起本程序的另一个实例（会话分离用）。
//!
//! 为什么用"新进程"而不是进程内新窗口：两个窗口共享一份内存状态时，
//! `state.json` 就有两个写者，退出先后不同就会互相覆盖（S22 的 ⑩ 那条）。
//! 新进程是**干净的一份**：它读交接单，写自己的现场。

use std::io;
use std::process::Command;

/// 用给定参数再起一个本程序实例，返回子进程号。
///
/// 不等待它退出：分离出去之后两个实例是平级的，谁先关都不影响另一个。
pub fn spawn_self(args: &[String]) -> io::Result<u32> {
    let exe = std::env::current_exe()?;
    let child = Command::new(exe).args(args).spawn()?;
    Ok(child.id())
}
