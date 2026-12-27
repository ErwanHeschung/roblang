//! `native` functions, whose code is in C.
//!
//! The compiler cannot see what they do, so each one is `private`: the code around decides what the
//! rest of the program can ask for.

use rob_ast::{Decl, DeclKind, Function, Mode, ModifierKind, Type, TypeKind};
use rob_diagnostics::{Code, Edit, Fix};
use rob_span::Span;

use crate::member::{has_modifier, type_decl};
use crate::{Checker, Prim, Ty};

/// The functions of the runtime start with it.
const RESERVED: &str = "rob_";

impl<'a> Checker<'a> {
    /// Checks a declaration outside of the types, and those that it contains.
    pub(crate) fn check_native(&mut self, decl: &'a Decl) {
        let members = type_decl(&decl.kind).map_or(&[][..], |item| item.members);
        let function = match &decl.kind {
            DeclKind::Function(function) => Some(function),
            _ => None,
        };
        for (decl, function) in members
            .iter()
            .map(|member| (member, None))
            .chain([(decl, function)])
        {
            let mut modifiers = decl.modifiers.iter();
            let Some(marker) = modifiers.find(|m| m.kind == ModifierKind::Native) else {
                continue;
            };
            match function {
                Some(function) => self.native_function(decl, function),
                None => {
                    let message = "only a function outside of a type can be 'native'";
                    let help = "write 'private native fun' outside, and call it from here";
                    self.wrong_native(marker.span, message.to_owned(), help);
                }
            }
        }
    }

    fn wrong_native(&mut self, span: Span, message: String, help: &str) {
        self.error(Code::WrongNative, span, message).help = Some(help.to_owned());
    }

    fn native_function(&mut self, decl: &Decl, function: &Function) {
        let name = &function.name;
        let text = &name.text;
        if !has_modifier(&decl.modifiers, ModifierKind::Private) {
            let mut modifiers = decl.modifiers.iter();
            let public = modifiers.find(|m| m.kind == ModifierKind::Public);
            let edit = match public {
                Some(public) => Edit::replace(public.span, "private"),
                None => Edit::insert(decl.span.start, "private "),
            };
            let message = format!("'{text}' is 'native', so it must be 'private'");
            let error = self.error(Code::WrongNative, name.span, message);
            let help =
                "C can break what Rob guarantees: give the other files a class or a function \
                        that calls it";
            error.help = Some(help.to_owned());
            error.fixes = vec![Fix::safe("make it 'private'", vec![edit])];
        }
        let is_c_name = text.is_ascii() && text != "main" && !text.starts_with(RESERVED);
        if !is_c_name {
            let message = format!("'{text}' cannot be the name of a 'native' function");
            let help = "it is the name of the function in C, and those of Rob are 'main' and \
                        'rob_...'";
            self.wrong_native(name.span, message, help);
        }
        if function.body.is_some() {
            let message = format!("'{text}' is 'native', so it cannot have a body");
            let help = "its code is in C: end the line with ';', or remove 'native'";
            self.wrong_native(name.span, message, help);
        }
        let others = [
            (function.is_async, "be 'async'"),
            (function.yields, "yield"),
            (function.throws.is_some(), "throw"),
            (!function.type_params.is_empty(), "have type parameters"),
        ];
        for (_, what) in others.iter().filter(|(is_there, _)| *is_there) {
            let message = format!("a 'native' function cannot {what}");
            let help = "C does not have this: write it in the Rob function that calls it";
            self.wrong_native(name.span, message, help);
        }
        for param in &function.params {
            let ty = self.lower(&param.ty, None);
            match param.mode {
                _ if ty == Ty::Unknown => {}
                Mode::Move => {
                    let message = format!("'{}' cannot be given away to C", param.name.text);
                    let help = "remove 'move': C reads the value, or changes it with 'mut'";
                    self.wrong_native(param.name.span, message, help);
                }
                Mode::Read => {
                    let inner = match &ty {
                        Ty::Option(inner) => inner,
                        ty => ty,
                    };
                    if let Ty::Function { .. } = inner {
                        self.called_by_c(&param.ty, inner);
                        continue;
                    }
                    let is_right = is_address(inner) || is_number(&ty);
                    if !is_right || param.ty.is_view() {
                        self.wrong_native_type(param.ty.span, &ty);
                    }
                }
                Mode::Mut => match &ty {
                    Ty::Prim(Prim::String) => {
                        let message = "C cannot change a 'String'".to_owned();
                        let help = "return a 'String?', which is a copy of what C gives";
                        self.wrong_native(param.ty.span, message, help);
                    }
                    _ => self.given_by_c(param.ty.span, &ty),
                },
            }
        }
        if let Some(result) = &function.result {
            let ty = self.lower(result, None);
            if result.is_view() {
                self.wrong_native_type(result.span, &ty);
            } else if !matches!(ty, Ty::Unknown | Ty::UNIT) {
                self.given_by_c(result.span, &ty);
            }
        }
    }

    /// The type of a lambda that C calls.
    fn called_by_c(&mut self, written: &Type, ty: &Ty) {
        let Ty::Function {
            modes,
            params,
            result,
            lends,
            throws,
        } = ty
        else {
            unreachable!("only a lambda comes here");
        };
        // The places of its parts, if the type is written here.
        let written = match &written.kind {
            TypeKind::Optional(inner) => inner,
            _ => written,
        };
        let parts = match &written.kind {
            TypeKind::Function { params, result, .. } => Some((params, result)),
            _ => None,
        };
        for (index, (mode, ty)) in modes.iter().zip(params).enumerate() {
            let span = parts.map_or(written.span, |(params, _)| params[index].1.span);
            if *mode != Mode::Read {
                let message = "C only gives numbers and addresses to a lambda".to_owned();
                let help = "remove 'mut' or 'move', with 'Pointer?' for an address";
                self.wrong_native(span, message, help);
            } else if *ty != Ty::Unknown {
                self.given_by_c(span, ty);
            }
        }
        let span = parts.map_or(written.span, |(_, result)| result.span);
        let is_other = matches!(**result, Ty::Unknown | Ty::UNIT);
        let is_text = |ty: &Ty| *ty == Ty::Prim(Prim::String);
        let inner = match &**result {
            Ty::Option(inner) => inner,
            ty => ty,
        };
        if !matches!(**throws, Ty::Unknown) && **throws != Ty::NOTHING {
            let message = "a lambda that C calls cannot throw".to_owned();
            let help =
                "C does not have errors: keep it in a variable that is outside of the lambda";
            self.wrong_native(written.span, message, help);
        }
        if is_text(inner) {
            let message = "a lambda cannot give a 'String' to C".to_owned();
            let help =
                "C would not know when the text ends: a lambda gives a number or a 'Pointer?'";
            self.wrong_native(span, message, help);
        } else if *lends || !(is_address(inner) || is_number(result) || is_other) {
            self.wrong_native_type(span, result);
        }
    }

    /// Any address that comes from C can be zero.
    fn given_by_c(&mut self, span: Span, ty: &Ty) {
        match ty {
            _ if is_number(ty) => {}
            Ty::Option(inner) if is_address(inner) => {}
            _ if is_address(ty) => {
                let message = format!("C can give no '{ty}', so this must be '{ty}?'");
                let edit = Edit::insert(span.end, "?");
                let error = self.error(Code::WrongNative, span, message);
                error.help = Some("the 'NULL' of C is 'None'".to_owned());
                error.fixes = vec![Fix::safe("add '?'", vec![edit])];
            }
            _ => self.wrong_native_type(span, ty),
        }
    }

    fn wrong_native_type(&mut self, span: Span, ty: &Ty) {
        let inner = match ty {
            Ty::Option(inner) => inner,
            ty => ty,
        };
        if let Ty::Function { .. } = inner {
            let message = "a lambda cannot be there for C".to_owned();
            let help = "C can only call a lambda that is a parameter of the 'native' function, without 'mut'";
            self.wrong_native(span, message, help);
            return;
        }
        let message = format!("C has no '{ty}'");
        let help =
            "a 'native' function uses numbers, 'Bool', 'String', 'Pointer', 'String?', 'Pointer?' and \
                    lambdas with these types";
        self.wrong_native(span, message, help);
    }
}

fn is_address(ty: &Ty) -> bool {
    *ty == Ty::Prim(Prim::String) || ty.is_std(&["Pointer"])
}

/// The types that are the same in C.
fn is_number(ty: &Ty) -> bool {
    use Prim::*;
    matches!(
        ty,
        Ty::Prim(Byte | Short | Int | Long | Float | Double | Bool)
    )
}
