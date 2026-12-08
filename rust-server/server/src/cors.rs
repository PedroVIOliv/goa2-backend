//! CORS opcional (`GOA2_CORS_ORIGINS` e `GOA2_CORS_ORIGIN_REGEX`), o `CORSMiddleware` do Starlette
//! que o `server/app.py` do Python monta: credenciais ligadas, todos os métodos e todos os
//! cabeçalhos. Desligado por padrão (sem as duas variáveis a camada nem existe). O frontend usa o
//! proxy do Worker e não precisa dele; só vale para quem fura o proxy com uma `VITE_API_URL`
//! absoluta.
//!
//! A expressão regular é a do Python (`re.fullmatch`). Sem biblioteca nova: `Pattern` lê o
//! subconjunto que um nome de origem pede (literais, `.`, `[...]`, `\d \w \s`, grupos, `|`, `* + ?
//! {m,n}`) e roda em tempo linear no tamanho da origem, sem recuo (uma expressão assim não trava o
//! servidor). O que ele não lê (referência a grupo, olhar adiante, sinalizadores) o servidor
//! recusa ao subir, como o Python recusa uma expressão inválida.

use axum::extract::{Request, State};
use axum::http::header::{
    CONTENT_LENGTH, CONTENT_TYPE, HeaderName, HeaderValue, ORIGIN, UPGRADE, VARY,
};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use std::sync::Arc;

const ALLOW_METHODS: [&str; 7] = ["DELETE", "GET", "HEAD", "OPTIONS", "PATCH", "POST", "PUT"];
const REQUEST_METHOD: &str = "access-control-request-method";
const REQUEST_HEADERS: &str = "access-control-request-headers";
const REQUEST_PRIVATE_NETWORK: &str = "access-control-request-private-network";

/// A política: `GOA2_CORS_ORIGINS` (lista separada por vírgulas; `*` libera todas) e
/// `GOA2_CORS_ORIGIN_REGEX`.
#[derive(Clone, Debug)]
pub struct Cors {
    origins: Vec<String>,
    all: bool,
    pattern: Option<Pattern>,
}

impl Cors {
    /// `None` quando nenhuma das duas variáveis diz nada (CORS desligado, o padrão).
    pub fn from_vars(origins: &str, regex: &str) -> Result<Option<Cors>, String> {
        let origins: Vec<String> = origins
            .split(',')
            .map(str::trim)
            .filter(|o| !o.is_empty())
            .map(str::to_string)
            .collect();
        let regex = regex.trim();
        if origins.is_empty() && regex.is_empty() {
            return Ok(None);
        }
        let pattern = if regex.is_empty() {
            None
        } else {
            Some(Pattern::new(regex).map_err(|e| format!("GOA2_CORS_ORIGIN_REGEX: {e}"))?)
        };
        Ok(Some(Cors {
            all: origins.iter().any(|o| o == "*"),
            origins,
            pattern,
        }))
    }

    fn allowed(&self, origin: &str) -> bool {
        self.all
            || self.pattern.as_ref().is_some_and(|p| p.full_match(origin))
            || self.origins.iter().any(|o| o == origin)
    }
}

/// O texto de um cabeçalho como o Starlette o lê (latin-1: um byte, um caractere).
fn latin1(value: &HeaderValue) -> String {
    value.as_bytes().iter().map(|&b| char::from(b)).collect()
}

/// O caminho inverso, para devolver o que veio.
fn header_value(text: &str) -> Option<HeaderValue> {
    let bytes: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(c).ok()).collect();
    HeaderValue::from_bytes(&bytes?).ok()
}

fn set(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if let Some(v) = header_value(value) {
        headers.insert(HeaderName::from_static(name), v);
    }
}

/// `Vary: Origin` (`MutableHeaders.add_vary_header`: acrescenta ao que já há).
fn add_vary(headers: &mut HeaderMap) {
    let vary = match headers.get(VARY) {
        Some(old) => format!("{}, Origin", latin1(old)),
        None => "Origin".to_string(),
    };
    set(headers, "vary", &vary);
}

/// A camada: `router.layer(middleware::from_fn_with_state(cors, cors::layer))`. O upgrade de
/// WebSocket passa direto, como no Starlette (que só olha `http`).
pub async fn layer(State(cors): State<Arc<Cors>>, request: Request, next: Next) -> Response {
    let origin = request.headers().get(ORIGIN).map(latin1);
    let websocket = request.headers().contains_key(UPGRADE);
    let Some(origin) = origin.filter(|_| !websocket) else {
        return next.run(request).await;
    };
    if request.method() == Method::OPTIONS && request.headers().contains_key(REQUEST_METHOD) {
        return preflight(&cors, &origin, request.headers());
    }
    let mut response = next.run(request).await;
    // Sempre as credenciais; a origem só se ela for permitida (a mesma, devolvida por extenso).
    let headers = response.headers_mut();
    set(headers, "access-control-allow-credentials", "true");
    if cors.allowed(&origin) {
        set(headers, "access-control-allow-origin", &origin);
        add_vary(headers);
    }
    response
}

/// `CORSMiddleware.preflight_response`: 200 `OK`, ou 400 com o que foi recusado.
fn preflight(cors: &Cors, origin: &str, request: &HeaderMap) -> Response {
    let text = |name: &str| request.get(name).map(latin1);
    let mut headers = HeaderMap::new();
    set(&mut headers, "vary", "Origin");
    set(
        &mut headers,
        "access-control-allow-methods",
        &ALLOW_METHODS.join(", "),
    );
    set(&mut headers, "access-control-max-age", "600");
    set(&mut headers, "access-control-allow-credentials", "true");

    let mut failures = Vec::new();
    if cors.allowed(origin) {
        set(&mut headers, "access-control-allow-origin", origin);
    } else {
        failures.push("origin");
    }
    if !text(REQUEST_METHOD).is_some_and(|m| ALLOW_METHODS.contains(&m.as_str())) {
        failures.push("method");
    }
    // Todos os cabeçalhos são permitidos: o que o navegador pediu volta como veio.
    if let Some(requested) = text(REQUEST_HEADERS) {
        set(&mut headers, "access-control-allow-headers", &requested);
    }
    if request.contains_key(REQUEST_PRIVATE_NETWORK) {
        failures.push("private-network");
    }
    let (status, body) = if failures.is_empty() {
        (StatusCode::OK, "OK".to_string())
    } else {
        (
            StatusCode::BAD_REQUEST,
            format!("Disallowed CORS {}", failures.join(", ")),
        )
    };
    headers.insert(CONTENT_LENGTH, HeaderValue::from(body.len()));
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    let mut response = Response::new(axum::body::Body::from(body));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

// ---- A expressão regular ---------------------------------------------------------------------

/// Teto do programa compilado: `a{1000}{1000}` não vira um milhão de instruções.
const MAX_PROGRAM: usize = 10_000;

#[derive(Clone, Debug)]
enum Node {
    Char(char),
    Any,
    Class(Vec<(char, char)>, bool),
    Start,
    End,
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    Rep(Box<Node>, u32, Option<u32>),
}

#[derive(Clone, Debug)]
enum Inst {
    Char(char),
    Any,
    Class(Vec<(char, char)>, bool),
    Start,
    End,
    Split(usize, usize),
    Jmp(usize),
    Match,
}

/// `re.compile(...).fullmatch(...)` do subconjunto descrito no topo do arquivo.
#[derive(Clone, Debug)]
pub struct Pattern {
    program: Vec<Inst>,
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

const DIGIT: [(char, char); 1] = [('0', '9')];
const WORD: [(char, char); 4] = [('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')];
const SPACE: [(char, char); 3] = [(' ', ' '), ('\t', '\r'), ('\u{1c}', '\u{1f}')];

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        self.pos += usize::from(found);
        found
    }

    fn alt(&mut self) -> Result<Node, String> {
        let mut branches = vec![self.cat()?];
        while self.eat('|') {
            branches.push(self.cat()?);
        }
        Ok(if branches.len() == 1 {
            branches.remove(0)
        } else {
            Node::Alt(branches)
        })
    }

    fn cat(&mut self) -> Result<Node, String> {
        let mut parts = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom()?;
            parts.push(self.quantified(atom)?);
        }
        Ok(Node::Cat(parts))
    }

    fn atom(&mut self) -> Result<Node, String> {
        let Some(c) = self.peek() else {
            return Err("fim inesperado da expressão".into());
        };
        self.pos += 1;
        Ok(match c {
            '(' => {
                if self.eat('?') {
                    // Só o grupo sem captura e o nomeado; olhar adiante, sinalizadores e o resto não.
                    if !self.eat(':') {
                        if !(self.eat('P') && self.eat('<')) {
                            return Err("construção `(?...` não suportada".into());
                        }
                        while self.peek().is_some_and(|c| c != '>') {
                            self.pos += 1;
                        }
                        if !self.eat('>') {
                            return Err("nome de grupo sem fecha".into());
                        }
                    }
                }
                let inner = self.alt()?;
                if !self.eat(')') {
                    return Err("parêntese sem fecha".into());
                }
                inner
            }
            '[' => self.class()?,
            '.' => Node::Any,
            '^' => Node::Start,
            '$' => Node::End,
            '*' | '+' | '?' => return Err("repetição sem nada antes".into()),
            '\\' => self.escape(false)?,
            c => Node::Char(c),
        })
    }

    /// Depois de `\`. Dentro de uma classe (`in_class`) só as formas que cabem lá.
    fn escape(&mut self, in_class: bool) -> Result<Node, String> {
        let Some(c) = self.peek() else {
            return Err("`\\` no fim da expressão".into());
        };
        self.pos += 1;
        let class = |ranges: &[(char, char)], negated: bool| Node::Class(ranges.to_vec(), negated);
        Ok(match c {
            'd' => class(&DIGIT, false),
            'D' if !in_class => class(&DIGIT, true),
            'w' => class(&WORD, false),
            'W' if !in_class => class(&WORD, true),
            's' => class(&SPACE, false),
            'S' if !in_class => class(&SPACE, true),
            'n' => Node::Char('\n'),
            'r' => Node::Char('\r'),
            't' => Node::Char('\t'),
            'A' if !in_class => Node::Start,
            'Z' if !in_class => Node::End,
            c if c.is_ascii_alphanumeric() => {
                return Err(format!("escape `\\{c}` não suportado"));
            }
            c => Node::Char(c),
        })
    }

    fn class(&mut self) -> Result<Node, String> {
        let negated = self.eat('^');
        let mut ranges: Vec<(char, char)> = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.peek() else {
                return Err("`[` sem fecha".into());
            };
            self.pos += 1;
            if c == ']' && !first {
                break;
            }
            first = false;
            let lo = if c == '\\' {
                match self.escape(true)? {
                    Node::Char(c) => c,
                    Node::Class(r, _) => {
                        ranges.extend(r);
                        continue;
                    }
                    _ => return Err("escape não suportado numa classe".into()),
                }
            } else {
                c
            };
            // `a-z`, mas `-` antes do `]` é o próprio `-`.
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|c| *c != ']') {
                self.pos += 1;
                let mut hi = self.peek().unwrap_or(lo);
                self.pos += 1;
                if hi == '\\' {
                    hi = match self.escape(true)? {
                        Node::Char(c) => c,
                        _ => return Err("intervalo inválido na classe".into()),
                    };
                }
                if hi < lo {
                    return Err("intervalo ao contrário na classe".into());
                }
                ranges.push((lo, hi));
            } else {
                ranges.push((lo, lo));
            }
        }
        Ok(Node::Class(ranges, negated))
    }

    /// `* + ?` e `{m}`, `{m,}`, `{,n}`, `{m,n}` (um `{` que não é isso é o próprio `{`), com o `?`
    /// preguiçoso, que não muda se a expressão inteira casa.
    fn quantified(&mut self, atom: Node) -> Result<Node, String> {
        let (min, max) = match self.peek() {
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('?') => (0, Some(1)),
            Some('{') => match self.braces() {
                Some(bounds) => {
                    self.eat('?');
                    return Ok(Node::Rep(Box::new(atom), bounds.0, bounds.1));
                }
                None => return Ok(atom),
            },
            _ => return Ok(atom),
        };
        self.pos += 1;
        self.eat('?');
        Ok(Node::Rep(Box::new(atom), min, max))
    }

    fn braces(&mut self) -> Option<(u32, Option<u32>)> {
        let close = self.chars[self.pos..].iter().position(|c| *c == '}')? + self.pos;
        let inner: String = self.chars[self.pos + 1..close].iter().collect();
        let number = |s: &str| s.parse::<u32>().ok().filter(|n| *n <= 1000);
        let bounds = match inner.split_once(',') {
            None => number(&inner).map(|n| (n, Some(n))),
            Some((lo, hi)) => {
                let lo = if lo.is_empty() { Some(0) } else { number(lo) };
                let hi = if hi.is_empty() {
                    Some(None)
                } else {
                    number(hi).map(Some)
                };
                lo.zip(hi)
            }
        }?;
        if bounds.1.is_some_and(|hi| hi < bounds.0) {
            return None;
        }
        self.pos = close + 1;
        Some(bounds)
    }
}

fn emit(node: &Node, out: &mut Vec<Inst>) -> Result<(), String> {
    if out.len() > MAX_PROGRAM {
        return Err("expressão grande demais".into());
    }
    match node {
        Node::Char(c) => out.push(Inst::Char(*c)),
        Node::Any => out.push(Inst::Any),
        Node::Class(r, n) => out.push(Inst::Class(r.clone(), *n)),
        Node::Start => out.push(Inst::Start),
        Node::End => out.push(Inst::End),
        Node::Cat(parts) => {
            for p in parts {
                emit(p, out)?;
            }
        }
        Node::Alt(branches) => {
            let mut jumps = Vec::new();
            for (i, b) in branches.iter().enumerate() {
                if i + 1 < branches.len() {
                    let split = out.len();
                    out.push(Inst::Split(split + 1, 0));
                    emit(b, out)?;
                    jumps.push(out.len());
                    out.push(Inst::Jmp(0));
                    let next = out.len();
                    out[split] = Inst::Split(split + 1, next);
                } else {
                    emit(b, out)?;
                }
            }
            let end = out.len();
            for j in jumps {
                out[j] = Inst::Jmp(end);
            }
        }
        Node::Rep(inner, min, max) => {
            for _ in 0..*min {
                emit(inner, out)?;
            }
            match max {
                None => {
                    let split = out.len();
                    out.push(Inst::Split(split + 1, 0));
                    emit(inner, out)?;
                    out.push(Inst::Jmp(split));
                    out[split] = Inst::Split(split + 1, out.len());
                }
                Some(max) => {
                    let mut splits = Vec::new();
                    for _ in *min..*max {
                        splits.push(out.len());
                        out.push(Inst::Split(out.len() + 1, 0));
                        emit(inner, out)?;
                    }
                    let end = out.len();
                    for s in splits {
                        out[s] = Inst::Split(s + 1, end);
                    }
                }
            }
        }
    }
    Ok(())
}

impl Pattern {
    pub fn new(source: &str) -> Result<Pattern, String> {
        let mut parser = Parser {
            chars: source.chars().collect(),
            pos: 0,
        };
        let node = parser.alt()?;
        if parser.pos < parser.chars.len() {
            return Err("parêntese fechado sem abrir".into());
        }
        let mut program = Vec::new();
        emit(&node, &mut program)?;
        program.push(Inst::Match);
        if program.len() > MAX_PROGRAM {
            return Err("expressão grande demais".into());
        }
        Ok(Pattern { program })
    }

    /// `fullmatch`: a expressão tem de cobrir o texto todo. Simula todos os caminhos de uma vez
    /// (um conjunto de estados por caractere): tempo de `texto x programa`, sem recuo.
    pub fn full_match(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let size = self.program.len();
        let mut now = Vec::with_capacity(size);
        let mut next = Vec::with_capacity(size);
        let mut seen = vec![usize::MAX; size];
        self.close(0, 0, chars.len(), 0, &mut seen, &mut now);
        for (i, &c) in chars.iter().enumerate() {
            next.clear();
            for &pc in &now {
                let hit = match &self.program[pc] {
                    Inst::Char(x) => *x == c,
                    Inst::Any => c != '\n',
                    Inst::Class(ranges, negated) => {
                        ranges.iter().any(|(lo, hi)| (*lo..=*hi).contains(&c)) != *negated
                    }
                    _ => false,
                };
                if hit {
                    self.close(pc + 1, i + 1, chars.len(), i + 1, &mut seen, &mut next);
                }
            }
            std::mem::swap(&mut now, &mut next);
        }
        now.iter()
            .any(|pc| matches!(self.program[*pc], Inst::Match))
    }

    /// Os estados a que se chega de `pc` sem consumir caractere (`seen` guarda a rodada em que cada
    /// um já entrou, e o laço `(a*)*` termina).
    fn close(
        &self,
        pc: usize,
        pos: usize,
        len: usize,
        round: usize,
        seen: &mut [usize],
        out: &mut Vec<usize>,
    ) {
        let mut stack = vec![pc];
        while let Some(pc) = stack.pop() {
            if seen[pc] == round {
                continue;
            }
            seen[pc] = round;
            match &self.program[pc] {
                Inst::Jmp(to) => stack.push(*to),
                Inst::Split(a, b) => {
                    stack.push(*b);
                    stack.push(*a);
                }
                Inst::Start => {
                    if pos == 0 {
                        stack.push(pc + 1);
                    }
                }
                Inst::End => {
                    if pos == len {
                        stack.push(pc + 1);
                    }
                }
                _ => out.push(pc),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pattern: &str, text: &str) -> bool {
        Pattern::new(pattern).unwrap().full_match(text)
    }

    #[test]
    fn the_pattern_reads_what_an_origin_needs() {
        let origin = r"https?://(localhost|127\.0\.0\.1)(:\d+)?";
        for ok in [
            "http://localhost",
            "https://localhost:3000",
            "http://127.0.0.1:8008",
        ] {
            assert!(matches(origin, ok), "{ok}");
        }
        for bad in [
            "http://localhost:",
            "ftp://localhost",
            "http://127x0x0x1",
            "http://localhost:3000/x",
            "xhttp://localhost",
        ] {
            assert!(!matches(origin, bad), "{bad}");
        }
        // `fullmatch`: nada de casar só o começo.
        assert!(!matches("abc", "abcd") && matches("abc", "abc") && !matches("abc", "ab"));
        assert!(matches(
            r"https://.*\.example\.com",
            "https://app.example.com"
        ));
        assert!(!matches(
            r"https://.*\.example\.com",
            "https://app.example.org"
        ));
        assert!(matches(r"[a-c]{2,3}x?", "abx") && !matches(r"[a-c]{2,3}x?", "abcdx"));
        assert!(matches(r"[^a-c]+", "xyz") && !matches(r"[^a-c]+", "xaz"));
        assert!(matches(r"(?:ab)*", "") && matches(r"(?:ab)*", "abab") && !matches("(ab)*", "aba"));
        assert!(matches(r"^a$", "a") && matches(r"a|b|", "") && matches(r"a{,2}", "aa"));
        assert!(matches(r"a{x", "a{x") && matches(r"[\w.-]+@x", "a.b-c_d@x"));
        // O laço de vazio dentro de vazio termina.
        assert!(matches(r"(a*)*b", "aaab") && !matches(r"(a*)*b", "aaa"));
    }

    #[test]
    fn what_the_pattern_cannot_read_is_refused_at_start() {
        for bad in [
            r"(a",
            r"a)",
            r"[a",
            r"*a",
            r"a\1",
            r"(?=a)",
            r"(?i)a",
            r"\bx",
            r"a{2,1}x[",
        ] {
            assert!(Pattern::new(bad).is_err(), "{bad}");
        }
        // Não trava: a expressão que faria o recuo explodir roda em tempo linear.
        let evil = Pattern::new("(a+)+$").unwrap();
        assert!(!evil.full_match(&format!("{}b", "a".repeat(5_000))));
        assert!(Pattern::new("((a{1000}){1000}){1000}").is_err());
    }

    #[test]
    fn the_policy_follows_the_starlette_middleware() {
        assert!(Cors::from_vars("", " ").unwrap().is_none());
        let cors = Cors::from_vars(" http://a.test , http://b.test,", r"https://.*\.c\.test")
            .unwrap()
            .unwrap();
        assert!(cors.allowed("http://a.test") && cors.allowed("http://b.test"));
        assert!(cors.allowed("https://x.c.test") && !cors.allowed("http://x.c.test"));
        assert!(!cors.allowed("http://a.test/") && !cors.allowed("null"));
        assert!(
            Cors::from_vars("*", "")
                .unwrap()
                .unwrap()
                .allowed("anything")
        );
        assert!(Cors::from_vars("", "(").is_err());
    }
}
