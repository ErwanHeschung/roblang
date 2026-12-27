//! What can be written at a place, for the completion of an editor. See `rob_resolve::HOLE`.

use rob_ast::{Arg, DeclKind, ExprKind, Mode};
use rob_resolve::{Target, HOLE};

use crate::call::Signature;
use crate::{globalize, Checker, Ty};

#[derive(Debug, Default)]
pub struct Hole {
    /// What can follow the dot.
    pub members: Vec<Member>,
    /// The functions that can receive this argument.
    pub calls: Vec<Shape>,
}

#[derive(Debug)]
pub struct Member {
    pub name: String,
    pub target: Target,
    pub kind: MemberKind,
}

#[derive(Debug)]
pub enum MemberKind {
    Field(Ty),
    /// One for each overload.
    Method(Vec<Shape>),
    Variant,
}

/// How to call a function. The type parameters of its object have their value.
#[derive(Debug)]
pub struct Shape {
    pub name: String,
    pub target: Target,
    /// The name of each parameter, and how it is written.
    pub params: Vec<(String, String)>,
    pub result: Ty,
}

impl Shape {
    /// `is_new` is for an object or a variant, which keeps everything it receives.
    fn new(signature: &Signature, is_new: bool) -> Self {
        let params = signature.params.iter().map(|param| {
            let mode = match param.mode {
                _ if is_new => "",
                Mode::Read => "",
                Mode::Mut => "mut ",
                Mode::Move => "move ",
            };
            let default = if param.has_default { " = ..." } else { "" };
            let text = format!("{mode}{}: {}{default}", param.name, param.ty);
            (param.name.clone(), text)
        });
        Self {
            name: signature.name.clone(),
            target: signature.function,
            params: params.collect(),
            result: signature.result.clone(),
        }
    }
}

impl Checker<'_> {
    pub(crate) fn members_here(&mut self, ty: &Ty, is_static: bool) {
        // An expression can be read several times.
        if !self.hole.members.is_empty() {
            return;
        }
        let mut names = self.find_member(ty, HOLE).names;
        names.sort();
        names.dedup();
        if self.is_droppable(ty) {
            // The compiler calls it.
            names.retain(|name| name != "drop");
        }
        let mut members = Vec::new();
        for name in names {
            let found = self.find_member(ty, &name);
            let can_use =
                |access: crate::member::Access| !access.is_hidden && access.is_static == is_static;
            if let Some(field) = found.field.filter(|field| can_use(field.access)) {
                members.push(Member {
                    name,
                    target: field.target,
                    kind: MemberKind::Field(field.ty),
                });
                continue;
            }
            let methods = found.methods.iter().filter(|method| can_use(method.access));
            let shapes: Vec<_> = methods.map(|m| Shape::new(&m.signature, false)).collect();
            if let Some(first) = shapes.first() {
                members.push(Member {
                    name,
                    target: first.target,
                    kind: MemberKind::Method(shapes),
                });
            }
        }
        let decl = self.nominal(ty).filter(|_| is_static);
        if let Some((DeclKind::Enum(item), origin)) =
            decl.and_then(|(decl, _)| self.declaration(decl))
        {
            members.extend(item.variants.iter().map(|variant| Member {
                name: variant.name.text.clone(),
                target: globalize(Target::Variant(variant.name.span), origin),
                kind: MemberKind::Variant,
            }));
        }
        self.hole.members = members;
    }

    pub(crate) fn calls_here(&mut self, signatures: &[Signature], args: &[Arg]) {
        let is_hole = |arg: &Arg| matches!(&arg.value.kind, ExprKind::Ident(name) if name == HOLE);
        if self.hole.calls.is_empty() && args.iter().any(is_hole) {
            let shapes = signatures.iter().map(|signature| {
                let kind = self.declaration(signature.function);
                let is_class = matches!(kind, Some((DeclKind::Class(_), _)));
                let is_new = is_class || matches!(signature.function, Target::Variant(_));
                Shape::new(signature, is_new)
            });
            self.hole.calls = shapes.collect();
        }
    }
}
