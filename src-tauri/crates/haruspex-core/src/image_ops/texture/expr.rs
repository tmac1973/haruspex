//! A pattern written as a short formula, for what no layer covers.
//!
//! It can't fail to tile: a formula has no `x` or `y` to read, only inputs that
//! wrap at the tile's edge, and whatever is made of those wraps too. That, and
//! refusals a model can act on, are why this is our own parser and not a crate.

use image::RgbaImage;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::cells::{smooth_cell_values, smooth_fbm};
use super::noise::{cell_values, fbm, fbm_shaped, ridge, variant_seed, Field, Rng};
use crate::image_ops::ground::lightness;

const MAX_CHARS: usize = 400;
const MAX_NODES: usize = 80;
const MAX_DEPTH: usize = 16;
const MAX_FIELDS: usize = 8;

/// The most times an input repeats across the tile.
const MAX_REPEAT: i32 = 16;
/// How many different fields of one kind and size there are to pick from.
const MAX_PICK: i32 = 99;

/// A formula read and checked.
#[derive(Debug, PartialEq)]
pub struct Expr {
    root: Node,
    /// The random fields it reads, each once.
    fields: Vec<Source>,
    regular: bool,
}

/// A random field, drawn once however often it is read.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Source {
    kind: Kind,
    cells: u32,
    pick: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Noise,
    Ridged,
    /// `cell` and `cell_edge` of one size and pick are of the same cells.
    Cells,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Saw,
    Tri,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Less,
    LessEq,
    More,
    MoreEq,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Func {
    Min,
    Max,
    Abs,
    Floor,
    Fract,
    Sqrt,
    Pow,
    Sin,
    Clamp,
    Mix,
    Step,
    Smoothstep,
}

/// Every function, with how many arguments it takes.
const FUNCS: [(&str, Func, usize); 12] = [
    ("min", Func::Min, 2),
    ("max", Func::Max, 2),
    ("abs", Func::Abs, 1),
    ("floor", Func::Floor, 1),
    ("fract", Func::Fract, 1),
    ("sqrt", Func::Sqrt, 1),
    ("pow", Func::Pow, 2),
    ("sin", Func::Sin, 1),
    ("clamp", Func::Clamp, 3),
    ("mix", Func::Mix, 3),
    ("step", Func::Step, 2),
    ("smoothstep", Func::Smoothstep, 3),
];

const INPUTS: &str = "wave_x, wave_y, wave, saw_x, saw_y, tri_x, tri_y, noise, ridged, cell, \
                      cell_edge, under";

#[derive(Debug, PartialEq)]
enum Node {
    Number(f32),
    /// A sine, 0 to 1, this many times across and down.
    Wave(i32, i32),
    /// The shape, whether it runs down the tile, and how many times.
    Ramp(Shape, bool, i32),
    /// A value of the field at this place in the formula's list.
    Field(usize),
    /// How far into its cell a pixel is.
    CellEdge(usize),
    Under,
    Negative(Box<Node>),
    Binary(Op, Box<Node>, Box<Node>),
    Call(Func, Vec<Node>),
}

/// A formula in JSON. A bare number is one too: models write `"cover": 0.5`.
pub fn written<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    match Value::deserialize(d)? {
        Value::String(text) => Ok(text),
        Value::Number(n) => Ok(n.to_string()),
        _ => Err(serde::de::Error::custom(
            "a formula is text, such as \"noise(4)\"",
        )),
    }
}

/// As [`written`], for one that can be left out or null.
pub fn written_maybe<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match Value::deserialize(d)? {
        Value::Null => Ok(None),
        v => written(v).map(Some).map_err(serde::de::Error::custom),
    }
}

/// Read a formula, or say where it goes wrong and what was expected there.
pub fn parse(text: &str) -> Result<Expr, String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() > MAX_CHARS {
        return Err(format!(
            "at most {MAX_CHARS} characters; this has {}.",
            chars.len()
        ));
    }
    let mut p = Parser {
        chars,
        at: 0,
        nodes: 0,
        depth: 0,
        fields: vec![],
        regular: false,
    };
    let root = p.comparison()?;
    p.space();
    if p.at < p.chars.len() {
        return Err(p.expected("an operator or the end"));
    }
    Ok(Expr {
        root,
        fields: p.fields,
        regular: p.regular,
    })
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    nodes: usize,
    depth: usize,
    fields: Vec<Source>,
    regular: bool,
}

type Parsed<T = Node> = Result<T, String>;

impl Parser {
    fn space(&mut self) {
        while self.chars.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
    }

    /// The next character that isn't a space.
    fn peek(&mut self) -> Option<char> {
        self.space();
        self.chars.get(self.at).copied()
    }

    fn take(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        self.at += found as usize;
        found
    }

    fn error(&self, at: usize, what: impl std::fmt::Display) -> String {
        format!("at character {}: {what}.", at + 1)
    }

    fn expected(&mut self, what: &str) -> String {
        let found = match self.peek() {
            Some('=' | '!') => "found = or !; compare with <, <=, > or >=".to_string(),
            Some(c) => format!("found \"{c}\""),
            None => "found the end".to_string(),
        };
        self.error(self.at, format!("expected {what}, {found}"))
    }

    fn node(&mut self, node: Node) -> Parsed {
        self.nodes += 1;
        match self.nodes > MAX_NODES {
            true => Err(format!(
                "too long: at most {MAX_NODES} numbers, inputs and operators."
            )),
            false => Ok(node),
        }
    }

    fn comparison(&mut self) -> Parsed {
        let left = self.sum()?;
        let Some(c @ ('<' | '>')) = self.peek() else {
            return Ok(left);
        };
        self.at += 1;
        let or_equal = self.chars.get(self.at) == Some(&'=');
        self.at += or_equal as usize;
        let op = match (c, or_equal) {
            ('<', false) => Op::Less,
            ('<', true) => Op::LessEq,
            (_, false) => Op::More,
            (_, true) => Op::MoreEq,
        };
        let right = self.sum()?;
        if let Some('<' | '>') = self.peek() {
            return Err(self.error(
                self.at,
                "one comparison at a time; multiply two in brackets for both",
            ));
        }
        self.node(Node::Binary(op, left.into(), right.into()))
    }

    fn sum(&mut self) -> Parsed {
        let mut left = self.product()?;
        while let Some(c @ ('+' | '-')) = self.peek() {
            self.at += 1;
            let right = self.product()?;
            let op = if c == '+' { Op::Add } else { Op::Sub };
            left = self.node(Node::Binary(op, left.into(), right.into()))?;
        }
        Ok(left)
    }

    fn product(&mut self) -> Parsed {
        let mut left = self.unary()?;
        while let Some(c @ ('*' | '/')) = self.peek() {
            self.at += 1;
            let right = self.unary()?;
            let op = if c == '*' { Op::Mul } else { Op::Div };
            left = self.node(Node::Binary(op, left.into(), right.into()))?;
        }
        Ok(left)
    }

    /// Every way down into a formula passes here, so this is where its depth
    /// is kept.
    fn unary(&mut self) -> Parsed {
        if self.depth == MAX_DEPTH {
            return Err(self.error(self.at, format!("nested more than {MAX_DEPTH} deep")));
        }
        self.depth += 1;
        let node = match self.take('-') {
            true => {
                let of = self.unary()?;
                self.node(Node::Negative(of.into()))
            }
            false => self.primary(),
        };
        self.depth -= 1;
        node
    }

    fn primary(&mut self) -> Parsed {
        match self.peek() {
            Some('(') => {
                self.at += 1;
                let inside = self.comparison()?;
                match self.take(')') {
                    true => Ok(inside),
                    false => Err(self.expected("an operator or \")\"")),
                }
            }
            Some(c) if c.is_ascii_digit() || c == '.' => {
                let v = self.number()?;
                self.node(Node::Number(v))
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => self.named(),
            _ => Err(self.expected("a number, an input, a function or \"(\"")),
        }
    }

    fn number(&mut self) -> Parsed<f32> {
        let start = self.at;
        while (self.chars.get(self.at)).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
            self.at += 1;
        }
        let text: String = self.chars[start..self.at].iter().collect();
        text.parse()
            .map_err(|_| self.error(start, format!("\"{text}\" is not a number")))
    }

    fn named(&mut self) -> Parsed {
        let start = self.at;
        while (self.chars.get(self.at)).is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_') {
            self.at += 1;
        }
        let name: String = self.chars[start..self.at].iter().collect();
        if let "x" | "y" | "u" | "v" = name.as_str() {
            let axis = if matches!(name.as_str(), "x" | "u") {
                "x"
            } else {
                "y"
            };
            return Err(self.error(
                start,
                format!("there is no {name}; use saw_{axis} or wave_{axis}, which tile"),
            ));
        }
        let func = FUNCS.iter().find(|(n, ..)| *n == name);
        if func.is_none() && !INPUTS.split(", ").any(|n| n == name) {
            let funcs = FUNCS.map(|(n, ..)| n).join(", ");
            return Err(self.error(
                start,
                format!("there is no \"{name}\". Inputs: {INPUTS}. Functions: {funcs}"),
            ));
        }
        if !self.take('(') {
            return Err(self.expected(&format!("\"(\" after {name}")));
        }
        match func {
            Some((_, func, count)) => self.call(start, &name, *func, *count),
            None => self.input(start, &name),
        }
    }

    fn call(&mut self, start: usize, name: &str, func: Func, count: usize) -> Parsed {
        let mut args = vec![self.comparison()?];
        while self.take(',') {
            args.push(self.comparison()?);
        }
        if !self.take(')') {
            return Err(self.expected("\",\" or \")\""));
        }
        if args.len() != count {
            return Err(self.error(start, format!("{name} takes {count}, not {}", args.len())));
        }
        self.node(Node::Call(func, args))
    }

    /// An input's arguments: whole numbers written out, since only a whole
    /// number of repeats meets itself at the edge.
    fn whole_numbers(&mut self, name: &str) -> Parsed<Vec<i32>> {
        let mut args = vec![];
        while !self.take(')') {
            if !args.is_empty() && !self.take(',') {
                return Err(self.expected("\",\" or \")\""));
            }
            let negative = self.take('-');
            self.space();
            let start = self.at;
            let written = self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.');
            let v = if written { self.number()? } else { 0.5 };
            // Anything after the number makes it a formula.
            let whole = v.fract() == 0.0 && matches!(self.peek(), Some(',' | ')'));
            if !whole {
                return Err(self.error(
                    start,
                    format!("{name} takes whole numbers written out, so that it tiles"),
                ));
            }
            let v = v.min(1e6) as i32;
            args.push(if negative { -v } else { v });
        }
        Ok(args)
    }

    fn input(&mut self, start: usize, name: &str) -> Parsed {
        let args = self.whole_numbers(name)?;
        let refuse = |what: String| Err(self.error(start, what));
        let random = matches!(name, "noise" | "ridged" | "cell" | "cell_edge");
        let node = match name {
            "under" => match args.is_empty() {
                true => Node::Under,
                false => return refuse("under takes nothing: write under()".into()),
            },
            "wave" => match args[..] {
                [a, b] if (a, b) != (0, 0) && a.abs().max(b.abs()) <= MAX_REPEAT => {
                    self.regular |= a.abs().max(b.abs()) > 1;
                    Node::Wave(a, b)
                }
                _ => {
                    return refuse(format!(
                        "wave takes two whole numbers from -{MAX_REPEAT} to {MAX_REPEAT}, \
                         not both 0"
                    ))
                }
            },
            _ => {
                // One saw would jump, and one cell would meet itself, only at
                // the tile's edge.
                let least = if name.starts_with("saw") || name.starts_with("cell") {
                    2
                } else {
                    1
                };
                let (n, pick) = match args[..] {
                    [n] => (n, 1),
                    [n, pick] if random => (n, pick),
                    _ if random => {
                        return refuse(format!(
                            "{name} takes how many across, then which one of that size if \
                             you want another"
                        ))
                    }
                    _ => return refuse(format!("{name} takes 1 number, how many across")),
                };
                if !(least..=MAX_REPEAT).contains(&n) {
                    return refuse(format!("{name} takes {least} to {MAX_REPEAT}, not {n}"));
                }
                if !(1..=MAX_PICK).contains(&pick) {
                    return refuse(format!("{name}'s second number is 1 to {MAX_PICK}"));
                }
                self.regular |= !random && n > 1;
                let mut field = |kind| self.field(kind, n as u32, pick as u32);
                match name {
                    "wave_x" => Node::Wave(n, 0),
                    "wave_y" => Node::Wave(0, n),
                    "saw_x" => Node::Ramp(Shape::Saw, false, n),
                    "saw_y" => Node::Ramp(Shape::Saw, true, n),
                    "tri_x" => Node::Ramp(Shape::Tri, false, n),
                    "tri_y" => Node::Ramp(Shape::Tri, true, n),
                    "noise" => Node::Field(field(Kind::Noise)?),
                    "ridged" => Node::Field(field(Kind::Ridged)?),
                    "cell" => Node::Field(field(Kind::Cells)?),
                    _ => Node::CellEdge(field(Kind::Cells)?),
                }
            }
        };
        self.node(node)
    }

    fn field(&mut self, kind: Kind, cells: u32, pick: u32) -> Parsed<usize> {
        let source = Source { kind, cells, pick };
        if let Some(at) = self.fields.iter().position(|f| *f == source) {
            return Ok(at);
        }
        if self.fields.len() == MAX_FIELDS {
            return Err(format!(
                "at most {MAX_FIELDS} different noise and cell inputs."
            ));
        }
        self.fields.push(source);
        Ok(self.fields.len() - 1)
    }
}

/// One field's values, and for cells how far into its cell each pixel is.
struct Drawn {
    value: Field,
    edge: Field,
}

/// What the formulas of one layer or mask read from.
pub struct Inputs {
    n: u32,
    /// This variant's seed and the first variant's. A field's own comes from
    /// one of these and its numbers, so it is the same field wherever it is
    /// written, and changing one part of a formula moves nothing else.
    seeds: (u64, Option<u64>),
    margin: u32,
    under: Field,
    smooth: bool,
}

impl Inputs {
    /// `under` is the tile so far.
    pub fn new(rng: &mut Rng, under: &RgbaImage) -> Self {
        Self {
            n: under.width(),
            seeds: rng.both(Rng::next_u64),
            margin: rng.margin,
            smooth: false,
            under: under.pixels().map(|p| lightness(p.0)).collect(),
        }
    }

    /// For the smooth style: points placed in design units, finer noise.
    pub fn smooth(rng: &mut Rng, n: u32, under: Field) -> Self {
        Self {
            n,
            seeds: rng.both(Rng::next_u64),
            margin: rng.margin,
            under,
            smooth: true,
        }
    }

    fn draw(&self, s: &Source) -> Drawn {
        let key = s.pick << 8 | s.cells << 2 | s.kind as u32;
        let mut rng = Rng::new(variant_seed(self.seeds.0, key));
        if let Some(first) = self.seeds.1 {
            rng.follow(variant_seed(first, key));
        }
        rng.margin = self.margin;
        let (value, edge) = match s.kind {
            Kind::Noise if self.smooth => {
                (smooth_fbm(&mut rng, self.n, [s.cells; 2], 4, |v| v), vec![])
            }
            Kind::Ridged if self.smooth => {
                (smooth_fbm(&mut rng, self.n, [s.cells; 2], 4, ridge), vec![])
            }
            Kind::Noise => (fbm(&mut rng, self.n, s.cells, 3), vec![]),
            Kind::Ridged => (fbm_shaped(&mut rng, self.n, [s.cells; 2], 3, ridge), vec![]),
            Kind::Cells if self.smooth => smooth_cell_values(&mut rng, self.n, s.cells),
            Kind::Cells => cell_values(&mut rng, self.n, s.cells),
        };
        Drawn { value, edge }
    }
}

impl Expr {
    /// Whether it reads anything that repeats on purpose, as a weave does. Once
    /// across the tile is no pattern: it puts one spot in every copy.
    pub fn regular(&self) -> bool {
        self.regular
    }

    /// Its value at every pixel, held to 0..1.
    pub fn draw(&self, from: &Inputs) -> Field {
        let fields: Vec<Drawn> = self.fields.iter().map(|s| from.draw(s)).collect();
        (0..from.n * from.n)
            .map(|i| {
                let at = At {
                    i: i as usize,
                    // The pixel's middle, so both ends of a row are as far
                    // from the edge.
                    x: ((i % from.n) as f32 + 0.5) / from.n as f32,
                    y: ((i / from.n) as f32 + 0.5) / from.n as f32,
                    fields: &fields,
                    under: &from.under,
                };
                at.value(&self.root).clamp(0.0, 1.0)
            })
            .collect()
    }
}

/// One pixel, for a formula to be worked out at.
struct At<'a> {
    i: usize,
    x: f32,
    y: f32,
    fields: &'a [Drawn],
    under: &'a Field,
}

impl At<'_> {
    fn value(&self, node: &Node) -> f32 {
        let truth = |b: bool| if b { 1.0 } else { 0.0 };
        let v = match node {
            Node::Number(v) => *v,
            Node::Wave(a, b) => {
                let turns = *a as f32 * self.x + *b as f32 * self.y;
                0.5 + 0.5 * (turns * std::f32::consts::TAU).sin()
            }
            Node::Ramp(shape, down, times) => {
                let v = (if *down { self.y } else { self.x } * *times as f32).fract();
                match shape {
                    Shape::Saw => v,
                    Shape::Tri => 1.0 - (2.0 * v - 1.0).abs(),
                }
            }
            Node::Field(f) => self.fields[*f].value[self.i],
            Node::CellEdge(f) => self.fields[*f].edge[self.i],
            Node::Under => self.under[self.i],
            Node::Negative(of) => -self.value(of),
            Node::Binary(op, a, b) => {
                let (a, b) = (self.value(a), self.value(b));
                match op {
                    Op::Add => a + b,
                    Op::Sub => a - b,
                    Op::Mul => a * b,
                    Op::Div => a / b,
                    Op::Less => truth(a < b),
                    Op::LessEq => truth(a <= b),
                    Op::More => truth(a > b),
                    Op::MoreEq => truth(a >= b),
                }
            }
            Node::Call(func, args) => {
                let arg = |k: usize| self.value(&args[k]);
                match func {
                    Func::Min => arg(0).min(arg(1)),
                    Func::Max => arg(0).max(arg(1)),
                    Func::Abs => arg(0).abs(),
                    Func::Floor => arg(0).floor(),
                    Func::Fract => arg(0) - arg(0).floor(),
                    Func::Sqrt => arg(0).sqrt(),
                    Func::Pow => arg(0).powf(arg(1)),
                    Func::Sin => arg(0).sin(),
                    // Not `f32::clamp`, which panics when they are reversed.
                    Func::Clamp => arg(0).max(arg(1)).min(arg(2)),
                    Func::Mix => arg(0) + (arg(1) - arg(0)) * arg(2),
                    Func::Step => truth(arg(1) >= arg(0)),
                    Func::Smoothstep => {
                        let (from, to) = (arg(0), arg(1));
                        let t = ((arg(2) - from) / (to - from)).clamp(0.0, 1.0);
                        t * t * (3.0 - 2.0 * t)
                    }
                }
            }
        };
        // 1/0 and sqrt(-1) count as 0, wherever in the formula they are.
        if v.is_finite() {
            v
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat() -> RgbaImage {
        RgbaImage::from_pixel(16, 16, image::Rgba([128, 128, 128, 255]))
    }

    fn draw(text: &str) -> Field {
        let e = parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        e.draw(&Inputs::new(&mut Rng::new(5), &flat()))
    }

    /// A formula of numbers alone, which is the same everywhere.
    fn number(text: &str) -> f32 {
        draw(text)[0]
    }

    fn refused(text: &str, why: &str) {
        let e = parse(text).expect_err(text);
        assert!(e.contains(why), "{text}: {e}");
    }

    #[test]
    fn a_bare_number_is_a_formula() {
        use super::super::recipe::Layer;
        let read = |value: Value, cover: Value| {
            let l =
                serde_json::json!({ "type": "expr", "value": value, "ramp": [], "cover": cover });
            match serde_json::from_value(l).map_err(|e| e.to_string())? {
                Layer::Expr { value, cover, .. } => Ok((value, cover)),
                _ => Err("another layer".to_string()),
            }
        };
        assert_eq!(
            read(1.into(), 0.5.into()),
            Ok(("1".into(), Some("0.5".into())))
        );
        assert_eq!(read("1".into(), Value::Null), Ok(("1".into(), None)));
        let e = read(true.into(), Value::Null).unwrap_err();
        assert!(e.contains("a formula is text"), "{e}");
    }

    #[test]
    fn it_works_out_sums_in_the_usual_order() {
        for (text, want) in [
            ("0.1 + 0.2 * 3", 0.7),
            ("(0.1 + 0.2) * 3", 0.9),
            ("0.9 - 0.3 - 0.2", 0.4),
            ("8 / 4 / 4", 0.5),
            ("-0.5 + 1", 0.5),
            ("1 - -0.5 * -1", 0.5),
            ("0.1 + 0.2 < 0.4", 1.0),
            ("0.5 >= 0.5", 1.0),
            ("0.5 > 0.5", 0.0),
            ("(1 < 2) * 0.25", 0.25),
            ("min(0.2, 0.4) + max(0.1, 0.3)", 0.5),
            ("abs(-0.5)", 0.5),
            ("floor(1.75) / 2", 0.5),
            ("fract(-0.25)", 0.75),
            ("sqrt(0.25)", 0.5),
            ("pow(0.5, 2)", 0.25),
            ("clamp(5, 0, 0.5)", 0.5),
            ("clamp(5, 1, 0.5)", 0.5),
            ("mix(0.2, 0.6, 0.5)", 0.4),
            ("step(0.5, 0.4)", 0.0),
            ("step(0.5, 0.5)", 1.0),
            ("smoothstep(0, 1, 0.5)", 0.5),
            ("sin(0) + .5", 0.5),
            ("7", 1.0),
            ("-7", 0.0),
        ] {
            assert!((number(text) - want).abs() < 1e-5, "{text}");
        }
    }

    #[test]
    fn what_has_no_answer_counts_as_nothing() {
        for text in [
            "1 / 0",
            "sqrt(-1)",
            "0 / 0",
            "pow(-1, 0.5)",
            "smoothstep(1, 1, 1)",
            "1 / (0 * noise(4))",
        ] {
            assert!(draw(text).iter().all(|v| *v == 0.0), "{text}");
        }
        assert_eq!(number("0.5 + 1 / 0"), 0.5);
    }

    #[test]
    fn it_refuses_what_would_not_tile_and_says_what_does() {
        refused(
            "x * 2",
            "at character 1: there is no x; use saw_x or wave_x",
        );
        refused("noise(4) + y", "at character 12: there is no y; use saw_y");
        refused("wave_x(2.5)", "whole numbers written out, so that it tiles");
        refused("wave_x(2 * 2)", "whole numbers written out");
        refused("noise(noise(4))", "whole numbers written out");
        refused("noise(4,)", "whole numbers written out");
        refused("wave_x(0)", "wave_x takes 1 to 16, not 0");
        refused("wave_x(-2)", "wave_x takes 1 to 16, not -2");
        refused("noise(17)", "noise takes 1 to 16, not 17");
        refused("saw_x(1)", "saw_x takes 2 to 16, not 1");
        refused("cell(1)", "cell takes 2 to 16, not 1");
        refused("cell_edge(1)", "cell_edge takes 2 to 16");
        refused("noise(4, 0)", "second number is 1 to 99");
        refused("wave_x(4, 2)", "wave_x takes 1 number");
        refused("noise()", "noise takes how many across");
        refused("wave(0, 0)", "not both 0");
        refused("wave(17, 1)", "from -16 to 16");
        refused("wave(3)", "wave takes two");
        refused("under(1)", "write under()");
    }

    #[test]
    fn it_says_where_it_stopped_and_what_it_wanted() {
        refused("", "at character 1: expected a number, an input");
        refused("1 +", "at character 4: expected a number");
        refused(
            "(1 + 2",
            "at character 7: expected an operator or \")\", found the end",
        );
        refused(
            "1 2",
            "at character 3: expected an operator or the end, found \"2\"",
        );
        refused("min(1)", "at character 1: min takes 2, not 1");
        refused("min(1; 2)", "at character 6: expected \",\" or \")\"");
        refused("noise 4", "expected \"(\" after noise");
        refused("1 == 1", "compare with <, <=, > or >=");
        refused("0 < 1 < 2", "one comparison at a time");
        refused("1.2.3", "\"1.2.3\" is not a number");
        refused("cos(1)", "there is no \"cos\". Inputs: wave_x");
        refused("a = 1", "there is no \"a\"");
        refused("é", "at character 1");
    }

    #[test]
    fn it_is_held_to_its_limits() {
        refused(&"1".repeat(401), "at most 400 characters; this has 401");
        let sum = |n: usize| vec!["1"; n].join("+");
        assert!(parse(&sum(40)).is_ok());
        refused(&sum(41), "at most 80 numbers");
        let deep = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
        assert!(parse(&deep(15)).is_ok());
        refused(&deep(16), "nested more than 16 deep");
        refused(&"-".repeat(300), "nested more than 16 deep");
        refused(&"abs(".repeat(99), "nested more than 16 deep");
        let fields = |n: usize| {
            let all: Vec<_> = (1..=n).map(|k| format!("noise(4,{k})")).collect();
            all.join("+")
        };
        assert!(parse(&fields(8)).is_ok());
        refused(&fields(9), "at most 8 different noise and cell inputs");
        // The same one again, and the edge of the same cells, are no more.
        let again = format!("{}+noise(4,1)", fields(7));
        assert_eq!(parse(&again).unwrap().fields.len(), 7);
        assert_eq!(parse("cell(4) * cell_edge(4)").unwrap().fields.len(), 1);
    }

    #[test]
    fn no_text_makes_it_panic() {
        let parts = [
            "(",
            ")",
            ",",
            "+",
            "-",
            "*",
            "/",
            "<",
            ">",
            "=",
            "1",
            "0.5",
            ".",
            "9999999999999",
            "noise",
            "noise(4)",
            "saw_x(",
            "wave(",
            "under()",
            "cell_edge(3,2)",
            "min(",
            "pow(",
            "sqrt(",
            " ",
            "x",
            "é",
            "\u{1F30B}",
            "_",
        ];
        let mut rng = Rng::new(9);
        let mut read = 0;
        for _ in 0..20_000 {
            let text: String = (0..1 + rng.below(12))
                .map(|_| parts[rng.below(parts.len())])
                .collect();
            if let Ok(e) = parse(&text) {
                read += 1;
                let from = Inputs::new(&mut Rng::new(1), &RgbaImage::new(4, 4));
                assert!(
                    e.draw(&from).iter().all(|v| (0.0..=1.0).contains(v)),
                    "{text}"
                );
            }
        }
        assert!(read > 100, "{read}");
    }

    #[test]
    fn a_field_is_one_wherever_it_is_written() {
        assert_eq!(draw("noise(4)"), draw("noise(4, 1)"));
        assert_eq!(draw("noise(4)"), draw("noise(4) + 0 * cell(3) * noise(5)"));
        assert_ne!(draw("noise(4)"), draw("noise(4, 2)"));
        assert_ne!(draw("noise(4)"), draw("ridged(4)"));
        assert!(draw("noise(4) - noise(4)").iter().all(|v| *v == 0.0));
    }

    #[test]
    fn inputs_read_as_the_guide_says() {
        let across = |text: &str| draw(text)[..16].to_vec();
        let saw = across("saw_x(2)");
        assert!(saw[0] < 0.1 && saw[7] > 0.9 && saw[8] == saw[0]);
        let tri = across("tri_x(1)");
        assert!(tri[0] < 0.1 && tri[7] > 0.9 && tri[0] == tri[15]);
        // Down the tile, not across it.
        assert!(across("saw_y(2) + 0.1").windows(2).all(|w| w[0] == w[1]));
        assert_eq!(draw("wave(3, 0)"), draw("wave_x(3)"));
        let under = number("under()");
        assert!((0.5..0.7).contains(&under), "{under}");
        let edge = draw("cell_edge(3)");
        assert!(edge.iter().any(|v| *v < 0.1) && edge.iter().any(|v| *v > 0.6));
        // One value to a cell.
        let mut values = draw("cell(3)");
        values.sort_by(f32::total_cmp);
        values.dedup();
        assert!((5..=9).contains(&values.len()), "{}", values.len());
    }

    #[test]
    fn it_knows_a_pattern_that_repeats_on_purpose() {
        assert!(parse("noise(4) * tri_x(4)").unwrap().regular());
        assert!(parse("wave(2, 1)").unwrap().regular());
        assert!(!parse("tri_x(1) * tri_y(1) + wave(1, -1)")
            .unwrap()
            .regular());
        assert!(!parse("noise(4) * cell_edge(3) + under()")
            .unwrap()
            .regular());
    }
}
