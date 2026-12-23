//! 界面文案的中英文切换。两种文案写在调用处：`tr("新建便签", "New Note")`。

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// 按设置切换界面语言，`setting` 取自 `AppSettings::language`。
pub fn set_language(setting: &str) {
    let locale = sys_locale::get_locale();
    ENGLISH.store(use_english(setting, locale.as_deref()), Ordering::Relaxed);
}

/// 设置为空时跟随系统：系统首选语言是中文就用中文，其余一律用英文。
fn use_english(setting: &str, locale: Option<&str>) -> bool {
    match setting {
        "zh" => false,
        "en" => true,
        _ => !locale.is_some_and(|l| l.to_ascii_lowercase().starts_with("zh")),
    }
}

pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if ENGLISH.load(Ordering::Relaxed) {
        en
    } else {
        zh
    }
}

#[cfg(test)]
mod tests {
    use super::use_english;

    #[test]
    fn follows_system_unless_overridden() {
        assert!(!use_english("", Some("zh-Hans-CN")));
        assert!(!use_english("", Some("zh_TW")));
        assert!(use_english("", Some("en-CN")));
        assert!(use_english("", Some("ja-JP")));
        assert!(use_english("", None));
        assert!(!use_english("zh", Some("en-US")));
        assert!(use_english("en", Some("zh-Hans-CN")));
    }
}
