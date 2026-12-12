//! Pinyin matching with ib-matcher.
//!
//! - Search and the palette use full pinyin and initials: "zw", "zhangwei"
//!   and "zhangw" all find 张伟.
//! - Jumping uses the same by default. With a double pinyin scheme, two
//!   keys spell the syllable of one character instead.
//!
//! Characters with several readings match by any of them.

use std::ops::Range;
use std::sync::LazyLock;

use ib_matcher::matcher::{IbMatcher, PinyinMatchConfig};
use ib_matcher::pinyin::{PinyinData, PinyinNotation};

static DATA: LazyLock<PinyinData> = LazyLock::new(|| {
    let mut notations = PinyinNotation::Ascii | PinyinNotation::AsciiFirstLetter;
    for s in Scheme::ALL {
        notations |= s.notation();
    }
    PinyinData::new(notations)
});

/// A double pinyin scheme, in which two keys spell one syllable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// 小鹤双拼.
    Xiaohe,
    /// 自然码.
    Ziranma,
    /// 微软双拼.
    Microsoft,
    /// 紫光双拼, also known as 华宇双拼.
    Ziguang,
    /// 智能 ABC.
    Abc,
    /// 拼音加加.
    Jiajia,
}

impl Scheme {
    pub const ALL: [Scheme; 6] =
        [Scheme::Xiaohe, Scheme::Ziranma, Scheme::Microsoft, Scheme::Ziguang, Scheme::Abc, Scheme::Jiajia];

    /// Returns the scheme with this name, as written in the settings
    /// (`xiaohe`, `ziranma`, `microsoft`, `ziguang`, `abc`, `jiajia`).
    pub fn from_name(name: &str) -> Option<Scheme> {
        Scheme::ALL.into_iter().find(|s| s.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Scheme::Xiaohe => "xiaohe",
            Scheme::Ziranma => "ziranma",
            Scheme::Microsoft => "microsoft",
            Scheme::Ziguang => "ziguang",
            Scheme::Abc => "abc",
            Scheme::Jiajia => "jiajia",
        }
    }

    fn notation(self) -> PinyinNotation {
        match self {
            Scheme::Xiaohe => PinyinNotation::DiletterXiaohe,
            Scheme::Ziranma => PinyinNotation::DiletterZrm,
            Scheme::Microsoft => PinyinNotation::DiletterMicrosoft,
            Scheme::Ziguang => PinyinNotation::DiletterThunisoft,
            Scheme::Abc => PinyinNotation::DiletterAbc,
            Scheme::Jiajia => PinyinNotation::DiletterJiajia,
        }
    }
}

pub struct Matcher(IbMatcher<'static>);

impl std::fmt::Debug for Matcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

fn build(pattern: &str, notations: PinyinNotation) -> Matcher {
    let config = PinyinMatchConfig::builder(notations).data(&DATA).case_insensitive(true).build();
    Matcher(IbMatcher::builder(pattern).pinyin(config).is_pattern_partial(true).build())
}

impl Matcher {
    /// Creates a matcher for full pinyin or initials, as letters or as
    /// pinyin, ignoring case.
    pub fn names(pattern: &str) -> Matcher {
        build(pattern, PinyinNotation::Ascii | PinyinNotation::AsciiFirstLetter)
    }

    /// Creates a matcher for full pinyin only, because initials match too
    /// much in running text.
    pub fn full(pattern: &str) -> Matcher {
        build(pattern, PinyinNotation::Ascii)
    }

    /// Creates a matcher for a double pinyin scheme, two keys per
    /// character. Letters also match themselves.
    pub fn double(pattern: &str, scheme: Scheme) -> Matcher {
        build(pattern, scheme.notation())
    }

    pub fn is_match(&self, haystack: &str) -> bool {
        self.0.is_match(haystack)
    }

    /// Returns the byte range of the first match.
    pub fn find(&self, haystack: &str) -> Option<Range<usize>> {
        self.0.find(haystack).map(|m| m.range())
    }
}

/// Returns whether a search term could be pinyin, meaning it has only
/// letters.
pub fn could_be_pinyin(term: &str) -> bool {
    !term.is_empty() && term.chars().all(|c| c.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_full_partial_and_initials() {
        for p in ["zw", "zhangwei", "zhangw", "ZhangWei", "zhang"] {
            assert!(Matcher::names(p).is_match("张伟"), "{p}");
        }
        assert!(Matcher::names("sjx").is_match("收件箱"));
        assert!(Matcher::names("git").is_match("GitHub"));
        assert!(!Matcher::names("lw").is_match("张伟"));
        // 曾 reads as both zeng and ceng.
        assert!(Matcher::names("zengguofan").is_match("曾国藩"));
        assert!(Matcher::names("cg").is_match("曾国"));
    }

    #[test]
    fn full_pinyin_ignores_initials() {
        assert!(Matcher::full("huiyi").is_match("关于下周的会议"));
        assert!(!Matcher::full("hy").is_match("会议"));
    }

    #[test]
    fn xiaohe_two_keys_one_character() {
        let m = |p| Matcher::double(p, Scheme::Xiaohe);
        // 张 zh-ang → v h; 伟 w-ei → w w; 邮 y-ou → y z; 件 j-ian → j m.
        assert_eq!(m("vh").find("小张伟"), Some(3..6));
        assert!(m("ww").is_match("张伟"));
        assert!(m("yz").is_match("新邮件"));
        assert!(m("jm").is_match("新邮件"));
        assert!(!m("zw").is_match("张伟"));
        assert!(m("gi").is_match("GitHub"), "letters still match themselves");
    }

    #[test]
    fn schemes_spell_syllables_differently() {
        // 箱 x-iang: 小鹤 l, 自然码 d, 微软 d, 紫光 g, 智能 ABC t, 拼音加加 h.
        for (scheme, keys) in [
            (Scheme::Xiaohe, "xl"),
            (Scheme::Ziranma, "xd"),
            (Scheme::Microsoft, "xd"),
            (Scheme::Ziguang, "xg"),
            (Scheme::Abc, "xt"),
            (Scheme::Jiajia, "xh"),
        ] {
            assert!(Matcher::double(keys, scheme).is_match("收件箱"), "{scheme:?} {keys}");
            assert_eq!(Scheme::from_name(scheme.name()), Some(scheme));
        }
        assert!(!Matcher::double("xl", Scheme::Ziranma).is_match("收件箱"));
        assert_eq!(Scheme::from_name("sogou"), None);
    }
}
