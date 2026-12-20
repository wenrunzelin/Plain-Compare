//! 内容指纹的阈值边界与取消生效点（T-05 / J-02）。
//! 放在集成测试里：`FileHasher` 是公开 API，且不依赖平台 lib 内部的文本测试夹具。

use std::fs;
use std::sync::Arc;

use pc_core::{CancelToken, ContentHash, FileCompare};
use pc_platform::file_hash::FileHasher;

fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("pc-hash-it-{tag}"));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn crc32_threshold_boundaries_are_exact() {
    let d = tmp("threshold");
    let mb = 1024 * 1024;

    // 阈值 0 = 关闭采样：再大的文件也全量。
    let big = d.join("big.bin");
    fs::write(&big, vec![1u8; 2 * mb]).unwrap();
    let h = FileHasher::new();
    let out = h.crc32(big.to_str().unwrap(), 0);
    assert!(out.digest.is_some());
    assert!(!out.sampled, "阈值 0 必须全量");

    // 正好等于阈值 → 采样（size < threshold 才全量）。
    let exact = d.join("exact.bin");
    fs::write(&exact, vec![2u8; mb]).unwrap();
    let out = h.crc32(exact.to_str().unwrap(), 1);
    assert!(out.digest.is_some());
    assert!(out.sampled, "达到阈值即采样");

    // 小一个字节 → 全量。
    let under = d.join("under.bin");
    fs::write(&under, vec![3u8; mb - 1]).unwrap();
    let out = h.crc32(under.to_str().unwrap(), 1);
    assert!(out.digest.is_some());
    assert!(!out.sampled, "不足阈值必须全量");

    // 阈值极大 → 不采样，结论 Full。
    let out = h.crc32(big.to_str().unwrap(), u32::MAX);
    assert!(out.digest.is_some());
    assert!(!out.sampled, "阈值极大时仍走全量");

    let _ = fs::remove_dir_all(&d);
}

#[test]
fn cancel_takes_effect_within_the_8mib_loop() {
    let d = tmp("cancel-loop");
    let mb = 1024 * 1024;
    let f = d.join("huge.bin");
    fs::write(&f, vec![0u8; 12 * mb]).unwrap();
    let path = f.to_string_lossy().into_owned();

    // md5：进度回调在第一段（8MiB）处拉取消，必须立刻返回"读不了"而不是读完整份。
    let token = CancelToken::new();
    let t2 = token.clone();
    let hasher = FileHasher::with_cancel(token).with_progress(Arc::new(move |_| t2.cancel()));
    let out = hasher.md5(&path);
    assert_eq!(out.digest, None, "取消后不得给出看起来算完的指纹");

    // crc32 全量读：取消旗在开跑前已立，读满 8MiB 检查点必须停（没有检查点会算完给结论）。
    let token = CancelToken::new();
    token.cancel();
    let hasher = FileHasher::with_cancel(token);
    let out = hasher.crc32(&path, 0);
    assert_eq!(out.digest, None, "CRC 全量读取消后不得给结论");

    // compare_pair：两侧各读 1MiB 块，累计 8MiB 时停。
    let pair = d.join("pair.bin");
    fs::write(&pair, vec![0u8; 12 * mb]).unwrap();
    let ppath = pair.to_string_lossy().into_owned();
    let token = CancelToken::new();
    let t2 = token.clone();
    let hasher = FileHasher::with_cancel(token).with_progress(Arc::new(move |_| t2.cancel()));
    assert_eq!(
        hasher.compare_pair(&path, &ppath),
        FileCompare::Unreadable,
        "逐字节比对取消后不能判相同"
    );

    let _ = fs::remove_dir_all(&d);
}
