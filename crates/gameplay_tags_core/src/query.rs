//! Tag queries (Unreal's FGameplayTagQuery) from a text expression:
//!
//! ```text
//! ALL(Status.Burning, Element.Fire) AND NOT (ANY(Status.Immune) OR NONE_EXACT(State.Alive))
//! ```
//!
//! Leaves test a container against tags: `ANY`, `ALL`, `NONE` (hierarchical) and their `_EXACT`
//! forms. They combine with `NOT` > `AND` > `OR` (that precedence) and parentheses.
//! Keywords are case-insensitive. Tag names are resolved once, when parsing.

use std::fmt;

use smallvec::SmallVec;

use crate::container::TagContainer;
use crate::table::{TagId, TagTable};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagQuery {
    root: Expr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaf {
    Any,
    All,
    None,
    AnyExact,
    AllExact,
    NoneExact,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Expr {
    Tags(Leaf, SmallVec<[TagId; 4]>),
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
}

/// Where and why an expression failed to parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryError {
    /// Byte offset in the expression.
    pub at: usize,
    pub message: String,
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "at {}: {}", self.at, self.message)
    }
}

impl TagQuery {
    pub fn parse(text: &str, table: &TagTable) -> Result<Self, QueryError> {
        let mut p = Parser {
            tokens: tokenize(text),
            pos: 0,
            table,
            end: text.len(),
        };
        let root = p.or()?;
        match p.peek() {
            None => Ok(Self { root }),
            Some(t) => Err(p.error_at(t.at, format!("unexpected '{}'", t.text))),
        }
    }

    pub fn matches(&self, table: &TagTable, tags: &TagContainer) -> bool {
        eval(&self.root, table, tags)
    }
}

fn eval(expr: &Expr, table: &TagTable, c: &TagContainer) -> bool {
    match expr {
        Expr::Tags(leaf, tags) => {
            let mut it = tags.iter().copied();
            match leaf {
                Leaf::Any => it.any(|t| c.has_tag(table, t)),
                Leaf::All => it.all(|t| c.has_tag(table, t)),
                Leaf::None => !it.any(|t| c.has_tag(table, t)),
                Leaf::AnyExact => it.any(|t| c.has_tag_exact(t)),
                Leaf::AllExact => it.all(|t| c.has_tag_exact(t)),
                Leaf::NoneExact => !it.any(|t| c.has_tag_exact(t)),
            }
        }
        Expr::And(all) => all.iter().all(|e| eval(e, table, c)),
        Expr::Or(any) => any.iter().any(|e| eval(e, table, c)),
        Expr::Not(e) => !eval(e, table, c),
    }
}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    at: usize,
}

/// Words and the punctuation `(`, `)`, `,`; whitespace separates.
fn tokenize(text: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut start = None;
    for (i, ch) in text.char_indices() {
        let punct = matches!(ch, '(' | ')' | ',');
        if punct || ch.is_whitespace() {
            if let Some(s) = start.take() {
                tokens.push(Token {
                    text: &text[s..i],
                    at: s,
                });
            }
            if punct {
                tokens.push(Token {
                    text: &text[i..i + 1],
                    at: i,
                });
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        tokens.push(Token {
            text: &text[s..],
            at: s,
        });
    }
    tokens
}

struct Parser<'a> {
    tokens: Vec<Token<'a>>,
    pos: usize,
    table: &'a TagTable,
    end: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<Token<'a>> {
        self.tokens.get(self.pos).copied()
    }

    fn next(&mut self) -> Result<Token<'a>, QueryError> {
        let t = self
            .peek()
            .ok_or_else(|| self.error_at(self.end, "unexpected end".into()))?;
        self.pos += 1;
        Ok(t)
    }

    fn keyword(&mut self, word: &str) -> bool {
        let found = self
            .peek()
            .is_some_and(|t| t.text.eq_ignore_ascii_case(word));
        self.pos += usize::from(found);
        found
    }

    fn expect(&mut self, punct: &str) -> Result<(), QueryError> {
        let t = self.next()?;
        if t.text == punct {
            Ok(())
        } else {
            Err(self.error_at(t.at, format!("expected '{punct}', found '{}'", t.text)))
        }
    }

    fn error_at(&self, at: usize, message: String) -> QueryError {
        QueryError { at, message }
    }

    fn or(&mut self) -> Result<Expr, QueryError> {
        let mut terms = vec![self.and()?];
        while self.keyword("OR") {
            terms.push(self.and()?);
        }
        Ok(if terms.len() == 1 {
            terms.pop().unwrap()
        } else {
            Expr::Or(terms)
        })
    }

    fn and(&mut self) -> Result<Expr, QueryError> {
        let mut terms = vec![self.not()?];
        while self.keyword("AND") {
            terms.push(self.not()?);
        }
        Ok(if terms.len() == 1 {
            terms.pop().unwrap()
        } else {
            Expr::And(terms)
        })
    }

    fn not(&mut self) -> Result<Expr, QueryError> {
        if self.keyword("NOT") {
            return Ok(Expr::Not(Box::new(self.not()?)));
        }
        self.atom()
    }

    fn atom(&mut self) -> Result<Expr, QueryError> {
        let t = self.next()?;
        if t.text == "(" {
            let e = self.or()?;
            self.expect(")")?;
            return Ok(e);
        }
        let leaf = match t.text.to_ascii_uppercase().as_str() {
            "ANY" => Leaf::Any,
            "ALL" => Leaf::All,
            "NONE" => Leaf::None,
            "ANY_EXACT" => Leaf::AnyExact,
            "ALL_EXACT" => Leaf::AllExact,
            "NONE_EXACT" => Leaf::NoneExact,
            _ => {
                let msg = format!(
                    "expected ANY, ALL, NONE (or _EXACT), NOT or '(', found '{}'",
                    t.text
                );
                return Err(self.error_at(t.at, msg));
            }
        };
        self.expect("(")?;
        let mut tags = SmallVec::new();
        loop {
            let t = self.next()?;
            let id = self
                .table
                .id(t.text)
                .ok_or_else(|| self.error_at(t.at, format!("unknown tag '{}'", t.text)))?;
            tags.push(id);
            if self.next()?.text == ")" {
                break;
            }
            self.pos -= 1;
            self.expect(",")?;
        }
        Ok(Expr::Tags(leaf, tags))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> TagTable {
        TagTable::build(
            [
                "Status.Burning",
                "Status.Immune",
                "Element.Fire",
                "State.Alive",
            ]
            .map(|t| (t, "")),
        )
        .0
    }

    fn holding(t: &TagTable, tags: &[&str]) -> TagContainer {
        tags.iter().map(|n| t.id(n).unwrap()).collect()
    }

    fn check(expr: &str, tags: &[&str]) -> bool {
        let t = setup();
        TagQuery::parse(expr, &t)
            .unwrap()
            .matches(&t, &holding(&t, tags))
    }

    #[test]
    fn leaves() {
        assert!(check("ANY(Status, Element.Fire)", &["Status.Burning"]));
        assert!(!check("ANY_EXACT(Status)", &["Status.Burning"]));
        assert!(check(
            "ALL(Status, Element)",
            &["Status.Burning", "Element.Fire"]
        ));
        assert!(!check("ALL(Status, Element)", &["Status.Burning"]));
        assert!(check(
            "ALL_EXACT(Status.Burning)",
            &["Status.Burning", "State.Alive"]
        ));
        assert!(check("NONE(Element)", &["Status.Burning"]));
        assert!(!check("NONE(Status)", &["Status.Burning"]));
        assert!(check("NONE_EXACT(Status)", &["Status.Burning"]));
    }

    #[test]
    fn precedence_not_and_or() {
        // NOT > AND > OR: a OR (b AND (NOT c)).
        let e = "ANY(Element) OR ANY(Status.Burning) AND NOT ANY(Status.Immune)";
        assert!(check(e, &["Element.Fire", "Status.Immune"]));
        assert!(check(e, &["Status.Burning"]));
        assert!(!check(e, &["Status.Burning", "Status.Immune"]));
        assert!(!check(
            "(ANY(Element) OR ANY(Status.Burning)) AND NOT ANY(Status.Immune)",
            &["Element.Fire", "Status.Immune"]
        ));
        assert!(check("not not any(State)", &["State.Alive"]));
    }

    #[test]
    fn errors_point_at_the_problem() {
        let t = setup();
        let err = |e: &str| TagQuery::parse(e, &t).unwrap_err();
        assert_eq!(err("ANY(Status.Nope)").at, 4);
        assert!(err("ANY(Status.Nope)").message.contains("unknown tag"));
        assert_eq!(err("ANY(Status").message, "unexpected end");
        assert_eq!(err("ANY()").at, 4);
        assert_eq!(err("ANY(Status) ALL(Status)").at, 12);
        assert_eq!(err("SOME(Status)").at, 0);
        assert_eq!(err("ANY(Status State)").at, 11);
        assert_eq!(err("").message, "unexpected end");
        assert_eq!(err("(ANY(Status)").message, "unexpected end");
    }
}
