use std::fmt;
use std::str::FromStr;

/// A language dolm can translate from or into.
///
/// The set is deliberately small. Both model families support far more, but
/// every language added here is a language the evaluation in Phase 1 has to
/// cover, and an untested direction is worse than a missing one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    De,
    En,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::De, Lang::En];

    /// The ISO 639-1 code, as both prompt templates expect it.
    pub fn code(self) -> &'static str {
        match self {
            Lang::De => "de",
            Lang::En => "en",
        }
    }

    /// The English name of the language.
    ///
    /// Both prompt formats spell the language out in English inside the
    /// instruction, so this is part of the prompt and not just a label. The
    /// golden tests in `dolm-models` pin it.
    pub fn english_name(self) -> &'static str {
        match self {
            Lang::De => "German",
            Lang::En => "English",
        }
    }
}

impl fmt::Display for Lang {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseLangError(pub String);

impl fmt::Display for ParseLangError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "unsupported language {:?}, expected one of: de, en",
            self.0
        )
    }
}

impl std::error::Error for ParseLangError {}

impl FromStr for Lang {
    type Err = ParseLangError;

    /// Accepts the bare code and the common regional forms (`de-DE`,
    /// `en_GB`). The region is dropped: Phase 0 doesn't distinguish British
    /// from American English, and pretending otherwise would be a lie in the
    /// prompt.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let base = s
            .split(['-', '_'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match base.as_str() {
            "de" => Ok(Lang::De),
            "en" => Ok(Lang::En),
            _ => Err(ParseLangError(s.to_owned())),
        }
    }
}

/// A translation direction. Source and target always differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LangPair {
    source: Lang,
    target: Lang,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SameLanguageError(pub Lang);

impl fmt::Display for SameLanguageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "source and target are both {}", self.0)
    }
}

impl std::error::Error for SameLanguageError {}

impl LangPair {
    pub fn new(source: Lang, target: Lang) -> Result<Self, SameLanguageError> {
        if source == target {
            return Err(SameLanguageError(source));
        }
        Ok(Self { source, target })
    }

    pub fn source(self) -> Lang {
        self.source
    }

    pub fn target(self) -> Lang {
        self.target
    }

    /// The same pair the other way round. The UI's swap button is this.
    pub fn reversed(self) -> Self {
        Self {
            source: self.target,
            target: self.source,
        }
    }
}

impl fmt::Display for LangPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}->{}", self.source, self.target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bare_and_regional_codes() {
        assert_eq!("de".parse(), Ok(Lang::De));
        assert_eq!("DE".parse(), Ok(Lang::De));
        assert_eq!("de-AT".parse(), Ok(Lang::De));
        assert_eq!("en_GB".parse(), Ok(Lang::En));
        assert_eq!("en-US".parse(), Ok(Lang::En));
    }

    #[test]
    fn rejects_unknown_and_empty_codes() {
        assert!("fr".parse::<Lang>().is_err());
        assert!("".parse::<Lang>().is_err());
        assert!("deu".parse::<Lang>().is_err());
    }

    #[test]
    fn codes_round_trip() {
        for lang in Lang::ALL {
            assert_eq!(lang.code().parse(), Ok(lang));
        }
    }

    #[test]
    fn a_pair_needs_two_languages() {
        assert_eq!(
            LangPair::new(Lang::De, Lang::De),
            Err(SameLanguageError(Lang::De))
        );
        let pair = LangPair::new(Lang::En, Lang::De).unwrap();
        assert_eq!(pair.reversed().source(), Lang::De);
        assert_eq!(pair.reversed().reversed(), pair);
        assert_eq!(pair.to_string(), "en->de");
    }
}
