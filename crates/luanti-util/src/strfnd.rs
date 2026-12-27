// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// Port of util/strfnd.h.

#[derive(Debug, Clone)]
pub struct BasicStrfnd<'a> {
    str_: std::borrow::Cow<'a, str>,
    pos: usize,
}

pub type Strfnd<'a> = BasicStrfnd<'a>;

impl<'a> BasicStrfnd<'a> {
    pub fn new(s: &'a str) -> Self {
        BasicStrfnd { str_: std::borrow::Cow::Borrowed(s), pos: 0 }
    }

    pub fn from_string(s: String) -> Self {
        BasicStrfnd { str_: std::borrow::Cow::Owned(s), pos: 0 }
    }

    pub fn start(&mut self, s: &str) {
        self.str_ = std::borrow::Cow::Owned(s.to_string());
        self.pos = 0;
    }

    pub fn where_(&self) -> usize {
        self.pos
    }

    pub fn to(&mut self, i: usize) {
        self.pos = i;
    }

    pub fn at_end(&self) -> bool {
        self.pos >= self.str_.len()
    }

    pub fn what(&self) -> String {
        self.str_.to_string()
    }

    pub fn next(&mut self, sep: &str) -> String {
        if self.pos >= self.str_.len() {
            return String::new();
        }

        let n = if sep.is_empty() {
            self.str_.len()
        } else {
            match self.str_[self.pos..].find(sep) {
                Some(idx) => self.pos + idx,
                None => self.str_.len(),
            }
        };
        let ret = self.str_[self.pos..n].to_string();
        self.pos = n + sep.len();
        ret
    }

    /// Returns substr up to the next occurrence of sep that isn't escaped with esc ('\\')
    pub fn next_esc(&mut self, sep: &str, esc: char) -> String {
        if self.pos >= self.str_.len() {
            return String::new();
        }

        let old_p = self.pos;
        let n;
        loop {
            let found = if sep.is_empty() {
                None
            } else {
                self.str_[self.pos..].find(sep).map(|idx| self.pos + idx)
            };
            match found {
                None => {
                    n = self.str_.len();
                    self.pos = n;
                    break;
                }
                Some(nfound) => {
                    self.pos = nfound + sep.len();
                    // check if escaped: char before the separator occurrence
                    if nfound > 0 {
                        // byte index of char before separator may not be a
                        // char boundary for multibyte UTF-8, but the upstream
                        // semantics operate on chars; use char-aware check.
                        let before = self.str_[..nfound].chars().next_back().unwrap_or(esc);
                        if before != esc {
                            n = nfound;
                            break;
                        }
                    } else {
                        n = nfound;
                        break;
                    }
                }
            }
        }

        self.str_[old_p..n].to_string()
    }

    pub fn skip_over(&mut self, chars: &str) {
        if let Some(p) = self.str_[self.pos..]
            .find(|c: char| !chars.contains(c))
            .map(|idx| self.pos + idx)
        {
            self.pos = p;
        }
    }
}
