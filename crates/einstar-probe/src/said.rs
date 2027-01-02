//! What the program says to the person who uses it. Each message carries its own mark from where
//! it is made, so that nobody has to guess from the words whether something went wrong.

use std::fmt;

/// From the best to the worst. The same words as in the report card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    /// Done as wanted.
    Good,
    /// Done, or going on, but there is something to know about it.
    Look,
    /// It was not done, or something was lost or does not work.
    Bad,
}

impl Mark {
    pub fn name(self) -> &'static str {
        match self {
            Mark::Good => "good",
            Mark::Look => "look",
            Mark::Bad => "bad",
        }
    }
}

/// Only made by `good`, `look` or `bad`: there is none without a mark.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub text: String,
    pub mark: Mark,
}

impl Said {
    pub fn good(text: impl Into<String>) -> Self {
        Said { text: text.into(), mark: Mark::Good }
    }

    pub fn look(text: impl Into<String>) -> Self {
        Said { text: text.into(), mark: Mark::Look }
    }

    pub fn bad(text: impl Into<String>) -> Self {
        Said { text: text.into(), mark: Mark::Bad }
    }

    /// Both in one, with the worse mark of the two.
    pub fn and(self, more: Said) -> Self {
        Said { text: format!("{}. {}", self.text.trim_end_matches('.'), more.text), mark: self.mark.max(more.mark) }
    }
}

impl std::ops::Deref for Said {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for Said {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_in_one_have_the_worse_mark() {
        let both = Said::good("Made one scan of both.").and(Said::look("You see it with less detail"));
        assert_eq!(both, Said::look("Made one scan of both. You see it with less detail"));
        assert_eq!(Said::bad("It is lost").and(both).mark, Mark::Bad);
    }
}
