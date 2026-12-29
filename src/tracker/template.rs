//! `{{ … }}` templates in definitions.

use std::collections::HashMap;

#[derive(Debug, Clone)]
pub enum Val {
    S(String),
    L(Vec<String>),
}

impl Val {
    fn truth(&self) -> bool {
        match self {
            Val::S(s) => !s.trim().is_empty(),
            Val::L(l) => !l.is_empty(),
        }
    }

    pub fn text(&self) -> String {
        match self {
            Val::S(s) => s.clone(),
            Val::L(l) => l.join(","),
        }
    }
}

/// Variables with their name including the dot, for example `.Config.username`. An unknown variable is empty.
#[derive(Debug, Clone, Default)]
pub struct Vars(HashMap<String, Val>);

impl Vars {
    pub fn set(&mut self, name: &str, value: impl Into<String>) {
        self.0.insert(name.into(), Val::S(value.into()));
    }

    pub fn set_list(&mut self, name: &str, value: Vec<String>) {
        self.0.insert(name.into(), Val::L(value));
    }

    pub fn get(&self, name: &str) -> String {
        self.0.get(name).map(Val::text).unwrap_or_default()
    }

    pub fn list(&self, name: &str) -> Vec<String> {
        match self.0.get(name) {
            Some(Val::L(l)) => l.clone(),
            Some(Val::S(s)) if !s.is_empty() => vec![s.clone()],
            _ => vec![],
        }
    }

    pub fn render(&self, template: &str) -> String {
        self.render_with(template, &|s| s.to_string())
    }

    /// Inserted values go through `escape`, the fixed text does not. The tracker address never changes.
    pub fn render_with(&self, template: &str, escape: &dyn Fn(&str) -> String) -> String {
        if !template.contains("{{") {
            return template.into();
        }
        let parts = split(template);
        let mut out = String::new();
        let mut run = Run { vars: self, escape, local: vec![] };
        let mut at = 0;
        while at < parts.len() {
            // A lone `end` or `else` is skipped.
            run.block(&parts, &mut at, true, &mut out);
            at += 1;
        }
        out
    }
}

enum Part<'a> {
    Text(&'a str),
    Action(&'a str),
}

fn split(mut s: &str) -> Vec<Part<'_>> {
    let mut out = vec![];
    while let Some((before, rest)) = s.split_once("{{") {
        let Some((action, after)) = rest.split_once("}}") else { break };
        if !before.is_empty() {
            out.push(Part::Text(before));
        }
        out.push(Part::Action(action.trim_matches(|c: char| c.is_whitespace() || c == '-')));
        s = after;
    }
    out.push(Part::Text(s));
    out
}

struct Run<'a> {
    vars: &'a Vars,
    escape: &'a dyn Fn(&str) -> String,
    local: Vec<(String, String)>,
}

impl Run<'_> {
    /// Prints everything up to the nearest `else` or `end` on the same level, `at` stays on it.
    fn block(&mut self, parts: &[Part], at: &mut usize, on: bool, out: &mut String) {
        while *at < parts.len() {
            match parts[*at] {
                Part::Text(t) => {
                    if on {
                        out.push_str(t);
                    }
                }
                Part::Action(a) => {
                    let (word, rest) = a.split_once(char::is_whitespace).unwrap_or((a, ""));
                    match word {
                        "else" | "end" => return,
                        "if" => {
                            let yes = self.eval(rest).truth();
                            *at += 1;
                            self.block(parts, at, on && yes, out);
                            if matches!(parts.get(*at), Some(Part::Action("else"))) {
                                *at += 1;
                                self.block(parts, at, on && !yes, out);
                            }
                        }
                        "range" => {
                            let (names, source) = rest.split_once(":=").map_or((vec![], rest), |(n, s)| (n.split(',').map(str::trim).collect(), s));
                            let items = match self.eval(source) {
                                Val::L(l) => l,
                                Val::S(s) if s.is_empty() => vec![],
                                Val::S(s) => vec![s],
                            };
                            let start = *at + 1;
                            // An empty list has to be walked through too, to find the end.
                            *at = start;
                            self.block(parts, at, false, out);
                            for (i, item) in items.iter().enumerate().filter(|_| on) {
                                let depth = self.local.len();
                                self.local.push((".".into(), item.clone()));
                                match names[..] {
                                    [index, value] => self.local.extend([(index.into(), i.to_string()), (value.into(), item.clone())]),
                                    [value] => self.local.push((value.into(), item.clone())),
                                    _ => {}
                                }
                                let mut inner = start;
                                self.block(parts, &mut inner, true, out);
                                self.local.truncate(depth);
                            }
                        }
                        _ if on => {
                            let v = self.eval(a).text();
                            out.push_str(&if a == ".Config.sitelink" { v } else { (self.escape)(&v) });
                        }
                        _ => {}
                    }
                }
            }
            *at += 1;
        }
    }

    fn eval(&self, text: &str) -> Val {
        let tokens = tokens(text);
        self.call(&tokens, &mut 0)
    }

    fn call(&self, t: &[Token], at: &mut usize) -> Val {
        let name = match t.get(*at) {
            Some(Token::Word(w)) if !w.starts_with(['.', '$']) => w.as_str(),
            _ => return self.atom(t, at),
        };
        *at += 1;
        let mut args = vec![];
        while *at < t.len() && !matches!(t[*at], Token::Close) {
            args.push(self.atom(t, at));
        }
        let arg = |i: usize| args.get(i).map(Val::text).unwrap_or_default();
        let flag = |b: bool| Val::S(if b { "True".into() } else { String::new() });
        match name {
            "or" => args.iter().find(|a| a.truth()).or(args.last()).cloned().unwrap_or(Val::S(String::new())),
            "and" => args.iter().find(|a| !a.truth()).or(args.last()).cloned().unwrap_or(Val::S(String::new())),
            "eq" => flag(arg(0) == arg(1)),
            "ne" => flag(arg(0) != arg(1)),
            "not" => flag(!args.first().is_some_and(Val::truth)),
            "join" => Val::S(match args.first() {
                Some(Val::L(l)) => l.join(&arg(1)),
                _ => arg(0),
            }),
            "re_replace" => Val::S(super::regex(&arg(1)).map_or(arg(0), |r| super::filters::replace_all(&r, &arg(0), &arg(2)))),
            // A number or another bare word.
            _ => Val::S(name.into()),
        }
    }

    fn atom(&self, t: &[Token], at: &mut usize) -> Val {
        let Some(token) = t.get(*at) else { return Val::S(String::new()) };
        *at += 1;
        match token {
            Token::Text(s) => Val::S(s.clone()),
            Token::Open => {
                let v = self.call(t, at);
                *at += 1;
                v
            }
            Token::Close => Val::S(String::new()),
            Token::Word(w) => {
                if let Some((_, v)) = self.local.iter().rev().find(|l| l.0 == *w) {
                    return Val::S(v.clone());
                }
                if w.starts_with(['.', '$']) { self.vars.0.get(w).cloned().unwrap_or(Val::S(String::new())) } else { Val::S(w.clone()) }
            }
        }
    }
}

enum Token {
    Open,
    Close,
    Text(String),
    Word(String),
}

fn tokens(s: &str) -> Vec<Token> {
    let (mut out, mut chars) = (vec![], s.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '(' => out.push(Token::Open),
            ')' => out.push(Token::Close),
            '"' => {
                let mut t = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' if chars.peek() == Some(&'"') => t.push(chars.next().unwrap_or('"')),
                        _ => t.push(c),
                    }
                }
                out.push(Token::Text(t));
            }
            c if c.is_whitespace() => {}
            c => {
                let mut t = String::from(c);
                while let Some(c) = chars.next_if(|c| !c.is_whitespace() && !"()\"".contains(*c)) {
                    t.push(c);
                }
                out.push(Token::Word(t));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates() {
        let mut v = Vars::default();
        v.set(".Keywords", "Silo S01");
        v.set(".Config.sort", "4");
        v.set(".Config.sitelink", "https://x.y/");
        v.set_list(".Categories", vec!["1".into(), "5".into()]);
        for (t, want) in [
            ("{{ range .Categories }}{{.}};{{end}}", "1;5;"),
            ("{{ range $i, $e := .Categories }}&c[{{$i}}]={{.}}{{end}}", "&c[0]=1&c[1]=5"),
            ("{{ if .Keywords }}a{{ else }}b{{ end }}{{ if .Nic }}a{{ else }}b{{ end }}", "ab"),
            ("{{ if and (eq .Config.sort \"4\") (.Keywords) }}x{{ if .Nic }}y{{ end }}z{{ else }}n{{ end }}", "xz"),
            ("{{ join .Categories \",\" }}|{{ or .Nic .Keywords }}|{{ re_replace .Keywords \"S0?(\\d+)\" \"seria $1\" }}", "1,5|Silo S01|Silo seria 1"),
            ("{{ range .Nic }}x{{ end }}bez zmeny {{ nedokoncene", "bez zmeny {{ nedokoncene"),
            ("{{ end }}a{{ else }}b", "ab"),
        ] {
            assert_eq!(v.render(t), want, "{t}");
        }
        assert_eq!(v.render_with("{{ .Config.sitelink }}q={{ .Keywords }}&x", &|s| s.replace(' ', "+")), "https://x.y/q=Silo+S01&x");
    }
}
