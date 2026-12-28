//! Random programs without errors, where values are given away, replaced or lost on each path.

use std::collections::BTreeSet;
use std::fmt::Write;

/// A program that uses the declarations in `common::TYPES`.
pub fn random_ends(random: &mut impl FnMut(usize) -> usize) -> String {
    let throws = random(2) == 0;
    let mut writer = Writer {
        random,
        out: String::new(),
        count: 0,
        values: vec![
            Value::new("p", Kind::Text, false),
            Value::new("q", Kind::User, false),
            Value::new("l", Kind::List, false),
            Value::new("o", Kind::Option, false),
        ],
        absent: BTreeSet::new(),
        moved: BTreeSet::new(),
        fixed: 0,
        can_throw: throws,
        in_loop: false,
        can_jump: true,
    };
    writer.block(5, 3);
    let throws = if throws { " throws Failure" } else { "" };
    format!(
        "fun f(move p: Text, move q: User, move l: List<Text>, move o: Text?, b: Bool): Unit{throws} \
         {{ {} }}",
        writer.out
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    User,
    List,
    Option,
}

#[derive(Clone)]
struct Value {
    name: String,
    kind: Kind,
    is_mut: bool,
}

impl Value {
    fn new(name: &str, kind: Kind, is_mut: bool) -> Self {
        let name = name.to_owned();
        Self { name, kind, is_mut }
    }
}

struct Writer<'r, R> {
    random: &'r mut R,
    out: String,
    count: usize,
    values: Vec<Value>,
    /// What can be missing here: a name, or `name.field`.
    absent: BTreeSet<String>,
    /// Everything that was given away at least once.
    moved: BTreeSet<String>,
    /// How many of the first values come from outside of the loop, so the code cannot take them.
    fixed: usize,
    can_throw: bool,
    in_loop: bool,
    /// Outside of a `finally` and of a lambda.
    can_jump: bool,
}

impl<R: FnMut(usize) -> usize> Writer<'_, R> {
    fn name(&mut self) -> String {
        self.count += 1;
        format!("v{}", self.count)
    }

    fn write(&mut self, code: &str) {
        self.out.push_str(code);
        self.out.push(' ');
    }

    fn take(&mut self, path: String) {
        self.moved.insert(path.clone());
        self.absent.insert(path);
    }

    fn is_whole(&self, name: &str) -> bool {
        let inside = format!("{name}.");
        let mut absent = self.absent.iter();
        !absent.any(|path| path == name || path.starts_with(&inside))
    }

    /// One of the values of this kind that the code can take, if it finds one.
    fn owned(&mut self, kind: Kind) -> Option<Value> {
        let count = self.values.len() - self.fixed;
        if count == 0 {
            return None;
        }
        let value = self.values[self.fixed + (self.random)(count)].clone();
        (value.kind == kind).then_some(value)
    }

    fn declare(&mut self, kind: Kind) {
        let name = self.name();
        let is_mut = (self.random)(2) == 0;
        let (ty, value) = match kind {
            Kind::Text => ("Text", "make()"),
            Kind::User => ("User", "User(make(), make())"),
            Kind::List => ("List<Text>", "List.of(make(), make())"),
            Kind::Option => ("Text?", "Some(make())"),
        };
        let word = if is_mut { "mut " } else { "" };
        self.write(&format!("{word}{name}: {ty} = {value};"));
        self.values.push(Value::new(&name, kind, is_mut));
    }

    /// Writes a block of statements. Returns whether the code can go on after it.
    fn block(&mut self, size: usize, depth: usize) -> bool {
        let known = self.values.len();
        let mut goes_on = true;
        for _ in 0..=(self.random)(size) {
            if goes_on {
                goes_on = self.statement(depth);
            }
        }
        self.values.truncate(known);
        goes_on
    }

    fn statement(&mut self, depth: usize) -> bool {
        match (self.random)(if depth == 0 { 15 } else { 23 }) {
            0 | 1 => self.declare(Kind::Text),
            2 => self.declare(Kind::User),
            3 => self.declare(Kind::List),
            4 => self.declare(Kind::Option),
            5 | 6 => {
                if let Some(value) = self.owned(Kind::Text) {
                    if self.is_whole(&value.name) {
                        self.write(&format!("send(move {});", value.name));
                        self.take(value.name);
                    }
                }
            }
            7 | 8 => self.take_user(),
            9 | 10 => self.replace(),
            11 => {
                let code = ["try riskySend(make());", "try risky();"][(self.random)(2)];
                if self.can_throw {
                    self.write(code);
                }
            }
            12 => return !self.jump(),
            13 => {
                let name = self.name();
                self.write(&format!("{name}: view Text = Box().look(); read({name});"));
            }
            14 => {
                let name = self.name();
                let code = [
                    "if (b) { c: Text = make(); d: Text = make(); c } else { make() }",
                    "match (Some(make())) { Some(t) -> t, None -> make() }",
                    "Some(make()) ?: make()",
                ][(self.random)(3)];
                self.write(&format!("{name}: Text = {code};"));
                self.values.push(Value::new(&name, Kind::Text, false));
            }
            15 | 16 => return self.choice(depth),
            17 => self.turns(depth),
            18 => self.given_turns(depth),
            19 | 20 => return self.guarded(depth),
            21 => self.lambda(depth),
            _ => return self.pattern(depth),
        }
        true
    }

    fn take_user(&mut self) {
        let Some(Value { name, .. }) = self.owned(Kind::User) else {
            return;
        };
        let field = ["name", "mail"][(self.random)(2)];
        let path = format!("{name}.{field}");
        if (self.random)(3) == 0 && self.is_whole(&name) {
            self.write(&format!("sendUser(move {name});"));
            self.take(name);
        } else if !self.absent.contains(&name) && !self.absent.contains(&path) {
            self.write(&format!("send(move {path});"));
            self.take(path);
        }
    }

    fn replace(&mut self) {
        let count = self.values.len();
        let value = self.values[(self.random)(count)].clone();
        let name = value.name;
        if !value.is_mut {
            return;
        }
        match value.kind {
            Kind::Text => self.write(&format!("{name} = make();")),
            Kind::Option => {
                let new = ["Some(make())", "None"][(self.random)(2)];
                self.write(&format!("{name} = {new};"));
            }
            Kind::List => self.write(&format!("{name} = List.of(make());")),
            Kind::User if (self.random)(2) == 0 => {
                self.write(&format!("{name} = User(make(), make());"));
            }
            Kind::User => {
                if !self.absent.contains(&name) {
                    self.write(&format!("{name}.mail = make();"));
                    self.absent.remove(&format!("{name}.mail"));
                }
                return;
            }
        }
        let inside = format!("{name}.");
        self.absent
            .retain(|path| *path != name && !path.starts_with(&inside));
    }

    /// Returns whether the code leaves the block.
    fn jump(&mut self) -> bool {
        if !self.can_jump {
            return false;
        }
        let code = match (self.random)(4) {
            0 if self.in_loop => "break;",
            1 if self.in_loop => "continue;",
            2 if self.can_throw => "throw Failure();",
            _ => "return;",
        };
        self.write(code);
        true
    }

    /// Reads several blocks, of which only one runs.
    fn branches(&mut self, count: usize, mut write: impl FnMut(&mut Self, usize) -> bool) -> bool {
        let before = self.absent.clone();
        let mut after = BTreeSet::new();
        let mut goes_on = false;
        for i in 0..count {
            self.absent.clone_from(&before);
            if write(self, i) {
                after.append(&mut self.absent);
                goes_on = true;
            }
        }
        self.absent = after;
        goes_on
    }

    fn choice(&mut self, depth: usize) -> bool {
        self.write("if (b) {");
        let has_else = (self.random)(2) == 0;
        self.branches(2, |writer, i| {
            if i == 0 {
                let goes_on = writer.block(3, depth - 1);
                writer.write("}");
                return goes_on;
            }
            if !has_else {
                return true;
            }
            writer.write("else {");
            let goes_on = writer.block(3, depth - 1);
            writer.write("}");
            goes_on
        })
    }

    /// The code of a loop: what it takes from outside is not there at the next turn.
    fn body(&mut self, declared: Option<&str>, depth: usize) {
        let (fixed, in_loop) = (self.fixed, self.in_loop);
        self.fixed = self.values.len();
        self.in_loop = true;
        if let Some(name) = declared {
            self.values.push(Value::new(name, Kind::Text, false));
        }
        let before = self.absent.clone();
        self.block(4, depth - 1);
        // What was replaced can still be absent, if there was no turn.
        self.absent.extend(before);
        if declared.is_some() {
            self.values.pop();
        }
        (self.fixed, self.in_loop) = (fixed, in_loop);
    }

    fn turns(&mut self, depth: usize) {
        self.write("while (b) {");
        self.body(None, depth);
        self.write("}");
    }

    fn given_turns(&mut self, depth: usize) {
        let name = self.name();
        let list = self.owned(Kind::List);
        match list.filter(|list| self.is_whole(&list.name)) {
            Some(list) => {
                self.write(&format!("for (move {name}: Text in move {}) {{", list.name));
                self.take(list.name);
            }
            None => self.write(&format!("for (move {name}: Text in List.of(make())) {{")),
        }
        self.body(Some(&name), depth);
        self.write("}");
    }

    fn guarded(&mut self, depth: usize) -> bool {
        let has_catch = !self.can_throw || (self.random)(3) > 0;
        let has_finally = !has_catch || (self.random)(2) == 0;
        let (can_throw, before) = (self.can_throw, self.absent.clone());
        let moved = std::mem::take(&mut self.moved);
        self.write("try {");
        let first = self.name();
        self.write(&format!("{first}: Text = make(); try risky();"));
        self.can_throw = true;
        let mut goes_on = self.block(3, depth - 1);
        self.can_throw = can_throw;
        self.write("}");
        // The error can come from any point of the block.
        let caught: BTreeSet<String> = before.union(&self.moved).cloned().collect();
        let mut after = match goes_on {
            true => self.absent.clone(),
            false => BTreeSet::new(),
        };
        if has_catch {
            self.absent = caught;
            self.write("catch (e: Failure) {");
            if self.block(3, depth - 1) {
                goes_on = true;
                after.append(&mut self.absent);
            }
            self.write("}");
        }
        if has_finally {
            let can_jump = std::mem::replace(&mut self.can_jump, false);
            self.can_throw = false;
            self.absent = before.union(&self.moved).cloned().collect();
            let start = self.absent.clone();
            self.write("finally {");
            self.block(3, depth - 1);
            self.write("}");
            self.can_jump = can_jump;
            self.can_throw = can_throw;
            after.extend(self.absent.difference(&start).cloned());
        }
        self.absent = after;
        self.moved.extend(moved);
        goes_on
    }

    fn lambda(&mut self, depth: usize) {
        let values = std::mem::take(&mut self.values);
        let fixed = std::mem::take(&mut self.fixed);
        let (can_throw, can_jump) = (self.can_throw, self.can_jump);
        (self.can_throw, self.can_jump) = (false, false);
        self.write("run(() -> {");
        self.declare(Kind::User);
        self.block(3, depth - 1);
        self.write("});");
        (self.can_throw, self.can_jump) = (can_throw, can_jump);
        (self.values, self.fixed) = (values, fixed);
    }

    fn pattern(&mut self, depth: usize) -> bool {
        let name = self.name();
        let value = self.owned(Kind::Option);
        let mut is_owned = true;
        match value.filter(|value| self.is_whole(&value.name)) {
            Some(value) if (self.random)(2) == 0 => {
                self.write(&format!("match (move {}) {{", value.name));
                self.take(value.name);
            }
            Some(value) => {
                self.write(&format!("match ({}) {{", value.name));
                is_owned = false;
            }
            None => self.write("match (Some(make())) {"),
        }
        write!(self.out, "Some({name}) -> {{ ").unwrap();
        let goes_on = self.branches(2, |writer, i| {
            if i == 0 && is_owned {
                writer.values.push(Value::new(&name, Kind::Text, false));
            }
            let goes_on = writer.block(3, depth - 1);
            if i == 0 && is_owned {
                writer.values.pop();
            }
            writer.write(["}, None -> {", "} };"][i]);
            goes_on
        });
        goes_on
    }
}
