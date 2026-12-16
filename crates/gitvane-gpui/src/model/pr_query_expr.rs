use std::ops::Range;

use shared_types::pr_query::PrQuery;

use super::pr_list_query::{NEGATION_PREFIX, token_spans};

pub(super) const KEYWORD_AND: &str = "AND";
pub(super) const KEYWORD_OR: &str = "OR";
pub(super) const GROUP_OPEN: char = '(';
pub(super) const GROUP_CLOSE: char = ')';
const MAX_GROUP_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GroupFault {
    Unbalanced,
    TooDeep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Open { negated: bool },
    Close,
    And,
    Or,
    Word(usize),
}

pub(super) struct Lexed {
    tokens: Vec<Token>,
    pub words: Vec<Range<usize>>,
    pub fault: Option<GroupFault>,
}

fn count(text: &str, wanted: char) -> usize {
    text.chars().filter(|character| *character == wanted).count()
}

pub(super) fn lex(input: &str) -> Lexed {
    let mut tokens = Vec::new();
    let mut words = Vec::new();
    let mut depth = 0;
    let mut fault = None;
    for span in token_spans(input) {
        let (mut start, mut end) = (span.start, span.end);
        loop {
            let Some(rest) = input.get(start..end) else { break };
            let (negated, body) = match rest.strip_prefix(NEGATION_PREFIX) {
                Some(body) => (true, body),
                None => (false, rest),
            };
            let Some(after) = body.strip_prefix(GROUP_OPEN) else { break };
            if depth == MAX_GROUP_DEPTH {
                fault.get_or_insert(GroupFault::TooDeep);
                break;
            }
            start = end - after.len();
            tokens.push(Token::Open { negated });
            depth += 1;
        }
        let mut closes = 0;
        while let Some(rest) = input.get(start..end) {
            let surplus = count(rest, GROUP_CLOSE) > count(rest, GROUP_OPEN);
            if !(surplus && rest.ends_with(GROUP_CLOSE)) {
                break;
            }
            if closes == depth {
                fault.get_or_insert(GroupFault::Unbalanced);
                break;
            }
            end -= GROUP_CLOSE.len_utf8();
            closes += 1;
        }
        if start < end {
            match input.get(start..end) {
                Some(KEYWORD_AND) => tokens.push(Token::And),
                Some(KEYWORD_OR) => tokens.push(Token::Or),
                Some(_) => {
                    tokens.push(Token::Word(words.len()));
                    words.push(start..end);
                }
                None => {
                    fault.get_or_insert(GroupFault::Unbalanced);
                }
            }
        }
        tokens.extend(std::iter::repeat_n(Token::Close, closes));
        depth -= closes;
    }
    if depth > 0 {
        fault.get_or_insert(GroupFault::Unbalanced);
    }
    Lexed { tokens, words, fault }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Expr {
    Leaf(usize),
    Not(Box<Expr>),
    All(Vec<Expr>),
    Any(Vec<Expr>),
}

fn collapse(mut items: Vec<Expr>, group: fn(Vec<Expr>) -> Expr) -> Option<Expr> {
    match items.len() {
        0 => None,
        1 => items.pop(),
        _ => Some(group(items)),
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    position: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.position).copied()
    }

    fn any(&mut self) -> Option<Expr> {
        let mut items = Vec::new();
        loop {
            items.extend(self.all());
            if self.peek() != Some(Token::Or) {
                break;
            }
            self.position += 1;
        }
        collapse(items, Expr::Any)
    }

    fn all(&mut self) -> Option<Expr> {
        let mut items = Vec::new();
        while let Some(token) = self.peek() {
            match token {
                Token::Word(index) => items.push(Expr::Leaf(index)),
                Token::And => {}
                Token::Open { negated } => {
                    self.position += 1;
                    let inner = self.any();
                    if self.peek() == Some(Token::Close) {
                        self.position += 1;
                    }
                    items.extend(
                        inner.map(|inner| if negated { Expr::Not(Box::new(inner)) } else { inner }),
                    );
                    continue;
                }
                Token::Close | Token::Or => break,
            }
            self.position += 1;
        }
        collapse(items, Expr::All)
    }
}

impl Lexed {
    pub(super) fn parse(&self) -> Option<Expr> {
        let mut parser = Parser { tokens: &self.tokens, position: 0 };
        let mut items = Vec::new();
        while parser.position < self.tokens.len() {
            items.extend(parser.any());
            if parser.peek() == Some(Token::Close) {
                parser.position += 1;
            }
        }
        collapse(items, Expr::All)
    }
}

fn conjuncts(query: PrQuery) -> Vec<PrQuery> {
    match query {
        PrQuery::And(items) => items,
        other => vec![other],
    }
}

fn disjuncts(query: PrQuery) -> Vec<PrQuery> {
    match query {
        PrQuery::Or(items) => items,
        other => vec![other],
    }
}

fn joined(
    items: &[Expr],
    leaf: &dyn Fn(usize) -> Option<PrQuery>,
    split: fn(PrQuery) -> Vec<PrQuery>,
    group: fn(Vec<PrQuery>) -> PrQuery,
) -> Option<PrQuery> {
    let mut parts: Vec<PrQuery> =
        items.iter().filter_map(|item| item.to_query(leaf)).flat_map(split).collect();
    match parts.len() {
        0 => None,
        1 => parts.pop(),
        _ => Some(group(parts)),
    }
}

impl Expr {
    pub(super) fn eval(&self, verdict: &dyn Fn(usize) -> Option<bool>) -> Option<bool> {
        match self {
            Self::Leaf(index) => verdict(*index),
            Self::Not(inner) => inner.eval(verdict).map(|held| !held),
            Self::All(items) => decide(items, verdict, false),
            Self::Any(items) => decide(items, verdict, true),
        }
    }

    pub(super) fn to_query(&self, leaf: &dyn Fn(usize) -> Option<PrQuery>) -> Option<PrQuery> {
        match self {
            Self::Leaf(index) => leaf(*index),
            Self::Not(inner) => inner.to_query(leaf).map(|query| PrQuery::Not(Box::new(query))),
            Self::All(items) => joined(items, leaf, conjuncts, PrQuery::And),
            Self::Any(items) => joined(items, leaf, disjuncts, PrQuery::Or),
        }
    }
}

fn decide(items: &[Expr], verdict: &dyn Fn(usize) -> Option<bool>, decisive: bool) -> Option<bool> {
    let mut decided = false;
    for item in items {
        match item.eval(verdict) {
            Some(held) if held == decisive => return Some(decisive),
            Some(_) => decided = true,
            None => {}
        }
    }
    decided.then_some(!decisive)
}
