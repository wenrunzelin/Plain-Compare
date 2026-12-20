//! 拉起本程序的另一个实例（通用进程集成）。
//!
//! 只提供"以给定参数再起一个本程序实例"这一项原语；何时拉起、交接什么内容、
//! 临时文件怎么命名与清理，都是使用方（业务域）自己的流程，不写进基座。

use std::io;
use std::process::Command;

/// 用给定参数再起一个本程序实例，返回子进程号。
///
/// 不等待它退出：调用方自己决定父子进程的生命周期（分离场景下两者平级）。
pub fn spawn_self(args: &[String]) -> io::Result<u32> {
    let exe = std::env::current_exe()?;
    let child = Command::new(exe).args(args).spawn()?;
    Ok(child.id())
}
