use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Ru,
    En,
}

impl Lang {
    pub fn from_code(code: &str) -> Self {
        if code.trim().eq_ignore_ascii_case("en") {
            Lang::En
        } else {
            Lang::Ru
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
        }
    }

    pub fn is_en(self) -> bool {
        matches!(self, Lang::En)
    }

    pub fn tr(self, ru: &'static str, en: &'static str) -> &'static str {
        if self.is_en() {
            en
        } else {
            ru
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set_language(code: &str) {
    let value = if Lang::from_code(code).is_en() { 1 } else { 0 };
    CURRENT.store(value, Ordering::Relaxed);
}

pub fn current() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == 1 {
        Lang::En
    } else {
        Lang::Ru
    }
}

pub fn is_en() -> bool {
    current().is_en()
}

pub fn tr(ru: &'static str, en: &'static str) -> &'static str {
    current().tr(ru, en)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_defaults_to_russian() {
        assert_eq!(Lang::from_code(""), Lang::Ru);
        assert_eq!(Lang::from_code("ru"), Lang::Ru);
        assert_eq!(Lang::from_code("en"), Lang::En);
        assert_eq!(Lang::from_code("EN"), Lang::En);
        assert_eq!(Lang::Ru.code(), "ru");
        assert_eq!(Lang::En.tr("Да", "Yes"), "Yes");
        assert_eq!(Lang::Ru.tr("Да", "Yes"), "Да");
    }
}
