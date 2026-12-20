//! **配置宿主（Shell 收口）**：配置服务 + 选项窗单例 + 已生效值共享单元 + 落盘/语言通道。
//!
//! 原来这几件散在 Shell 上（`config/live/options_window/save_config/load_lang` 五个字段）；
//! 收口到一处后，选项窗接线只经过本结构：
//! - `service`：`ConfigService` 唯一写入口（Shell 通过 `Deref` 当只读快照/写入口用）；
//! - `live`：主窗与选项窗共享的已生效值单元；
//! - `window`：选项窗单例句柄（只允许一个，`Err` = 已关）；
//! - `save` / `load_lang`：装配层注入的落盘与整包语言重载通道。

use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use std::sync::Arc;

use gpui::WindowHandle;
use pc_core::lang::LangPack;
use pc_core::{ConfigService, Settings};

use crate::app::options_window::OptionsWindow;

pub(crate) struct ConfigHost {
    pub(crate) service: ConfigService,
    pub(crate) live: Rc<RefCell<Settings>>,
    pub(crate) window: Option<WindowHandle<OptionsWindow>>,
    pub(crate) save: Option<Arc<dyn Fn(&Settings) -> Result<(), String> + Send + Sync>>,
    pub(crate) load_lang: Option<Arc<dyn Fn(&str) -> LangPack + Send + Sync>>,
}

impl ConfigHost {
    pub(crate) fn new(
        service: ConfigService,
        save: Option<Arc<dyn Fn(&Settings) -> Result<(), String> + Send + Sync>>,
        load_lang: Option<Arc<dyn Fn(&str) -> LangPack + Send + Sync>>,
    ) -> Self {
        let live = Rc::new(RefCell::new(service.effective().clone()));
        Self {
            service,
            live,
            window: None,
            save,
            load_lang,
        }
    }

    /// 把当前生效值写进共享单元（选项窗每帧拿它比对）。
    pub(crate) fn sync_live(&self) {
        *self.live.borrow_mut() = self.service.effective().clone();
    }

    /// 按注入通道落盘；未注入（测试/分离窗）时视同成功。
    pub(crate) fn save_now(&self) -> Result<(), String> {
        match &self.save {
            Some(save) => save(self.service.effective()),
            None => Ok(()),
        }
    }

    /// 按注入通道整包重载语言；未注入时返回 `None`。
    pub(crate) fn load_lang_pack(&self, tag: &str) -> Option<LangPack> {
        self.load_lang.as_ref().map(|load| load(tag))
    }
}

impl Deref for ConfigHost {
    type Target = ConfigService;
    fn deref(&self) -> &ConfigService {
        &self.service
    }
}

impl DerefMut for ConfigHost {
    fn deref_mut(&mut self) -> &mut ConfigService {
        &mut self.service
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_initialises_live_and_derefs_service() {
        let host = ConfigHost::new(ConfigService::boot(None), None, None);
        assert_eq!(host.effective(), &Settings::default());
        assert_eq!(*host.live.borrow(), Settings::default());
        assert!(host.window.is_none());
        assert!(host.save_now().is_ok());
        assert!(host.load_lang_pack("zh-CN").is_none());
    }

    #[test]
    fn service_write_via_deref_and_sync_live() {
        let mut host = ConfigHost::new(ConfigService::boot(None), None, None);
        host.set("ui.theme", "dark").unwrap();
        assert_eq!(host.live.borrow().ui.theme, "light", "未同步前共享单元不动");
        host.sync_live();
        assert_eq!(host.live.borrow().ui.theme, "dark");
    }
}
