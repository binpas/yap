//! RPL_ISUPPORT (005) state.

use crate::casemap::CaseMapping;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Isupport {
    /// (mode, symbol), highest rank first.
    pub prefix: Vec<(char, char)>,
    pub chantypes: String,
    pub casemapping: CaseMapping,
    pub network: Option<String>,
    pub chanmodes: [String; 4],
}

impl Default for Isupport {
    fn default() -> Self {
        Isupport {
            prefix: vec![('o', '@'), ('v', '+')],
            chantypes: "#&".to_string(),
            casemapping: CaseMapping::Rfc1459,
            network: None,
            chanmodes: ["b".into(), "k".into(), "l".into(), "imnpst".into()],
        }
    }
}

impl Isupport {
    /// Applies the tokens of one 005 line (params without the target nick and the trailing text).
    pub fn apply(&mut self, params: &[String]) {
        for token in params {
            if token.contains(' ') {
                continue;
            }
            let (key, value) = token.split_once('=').unwrap_or((token.as_str(), ""));
            match key {
                "PREFIX" => {
                    if let Some(rest) = value.strip_prefix('(')
                        && let Some((modes, symbols)) = rest.split_once(')')
                    {
                        self.prefix = modes.chars().zip(symbols.chars()).collect();
                    }
                }
                "CHANTYPES" => self.chantypes = value.to_string(),
                "CASEMAPPING" => {
                    if let Some(cm) = CaseMapping::from_token(value) {
                        self.casemapping = cm;
                    }
                }
                "NETWORK" => self.network = Some(value.to_string()),
                "CHANMODES" => {
                    let mut parts = value.splitn(4, ',');
                    for slot in self.chanmodes.iter_mut() {
                        *slot = parts.next().unwrap_or("").to_string();
                    }
                }
                _ => {}
            }
        }
    }

    pub fn is_channel(&self, target: &str) -> bool {
        target.chars().next().is_some_and(|c| self.chantypes.contains(c))
    }

    /// Splits leading membership symbols (multi-prefix aware) from a nick.
    pub fn split_prefixes<'a>(&self, entry: &'a str) -> (String, &'a str) {
        let start = entry
            .char_indices()
            .find(|(_, c)| !self.prefix.iter().any(|(_, s)| s == c))
            .map(|(i, _)| i)
            .unwrap_or(entry.len());
        (entry[..start].to_string(), &entry[start..])
    }

    /// 0 for the highest symbol; symbols not in PREFIX rank after all known ones.
    pub fn rank(&self, symbol: char) -> usize {
        self.prefix.iter().position(|(_, s)| *s == symbol).unwrap_or(self.prefix.len())
    }

    /// Rank of the best symbol in `prefixes`; no symbol ranks last.
    pub fn best_rank(&self, prefixes: &str) -> usize {
        prefixes.chars().map(|c| self.rank(c)).min().unwrap_or(self.prefix.len() + 1)
    }

    pub fn symbol_for_mode(&self, mode: char) -> Option<char> {
        self.prefix.iter().find(|(m, _)| *m == mode).map(|(_, s)| *s)
    }

    /// Whether a channel mode letter takes a parameter when set (`adding`) or unset.
    pub fn mode_takes_arg(&self, mode: char, adding: bool) -> bool {
        if self.symbol_for_mode(mode).is_some() {
            return true;
        }
        if self.chanmodes[0].contains(mode) || self.chanmodes[1].contains(mode) {
            return true;
        }
        adding && self.chanmodes[2].contains(mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(t: &[&str]) -> Vec<String> {
        t.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn applies_005() {
        let mut is = Isupport::default();
        is.apply(&tokens(&["PREFIX=(qaohv)~&@%+", "CHANTYPES=#", "CASEMAPPING=ascii", "NETWORK=Libera.Chat", "are supported by this server"]));
        assert_eq!(is.prefix.len(), 5);
        assert!(is.is_channel("#a"));
        assert!(!is.is_channel("&a"));
        assert_eq!(is.casemapping, CaseMapping::Ascii);
        assert_eq!(is.network.as_deref(), Some("Libera.Chat"));
        assert_eq!(is.split_prefixes("@+nick"), ("@+".to_string(), "nick"));
        assert_eq!(is.split_prefixes("nick"), (String::new(), "nick"));
        assert!(is.rank('~') < is.rank('@'));
        assert_eq!(is.rank('x'), 5);
    }
}
