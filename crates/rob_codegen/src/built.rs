//! The functions of the standard library that the compiler writes itself, and those of
//! `runtime.c`.

use inkwell::attributes::AttributeLoc;
use inkwell::intrinsics::Intrinsic;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FloatValue, IntValue, PointerValue};
use inkwell::{AddressSpace, FloatPredicate, IntPredicate};
use rob_mir::{Operand, Type};
use rob_types::{Prim, Ty};

use crate::function::{done, Writer};
use crate::layout::{array, cell, content, element};
use crate::thread::{atomic, mutex, task};
use crate::value::TEXT;

/// The type and the name of a function: `List<Int>` and `add` for `List<Int>.add(Int)`.
fn parts(name: &str) -> (&str, &str) {
    let mut depth = 0;
    let mut before = ' ';
    let mut dot = None;
    for (index, c) in name.char_indices() {
        match c {
            '(' | '<' => depth += 1,
            ')' => depth -= 1,
            '>' if before != '-' => depth -= 1,
            '.' if depth == 0 => dot = Some(index),
            _ => {}
        }
        before = c;
    }
    let (owner, method) = dot.map_or(("", name), |dot| (&name[..dot], &name[dot + 1..]));
    (owner, method.split(['(', '<']).next().unwrap_or(method))
}

impl<'c> Writer<'c, '_> {
    /// Calls a function of `runtime.c`. `None` if it gives nothing.
    pub(crate) fn runtime(
        &mut self,
        name: &str,
        args: &[BasicValueEnum<'c>],
    ) -> Option<BasicValueEnum<'c>> {
        let result: Option<BasicTypeEnum> = match name {
            "rob_text_compare" => Some(self.context.i32_type().into()),
            "rob_new" | "rob_new_field" => {
                Some(self.context.ptr_type(AddressSpace::default()).into())
            }
            _ => None,
        };
        self.runtime_as(name, args, result)
    }

    /// One owner less. Whether it was the last one, which must destroy the object.
    pub(crate) fn leave(&mut self, object: PointerValue<'c>, is_for_threads: bool) -> IntValue<'c> {
        let bool = self.context.bool_type();
        let result = self.memory(bool.into(), "");
        self.store(result, bool.const_zero());
        // A value that was given away is made of zeros.
        let is_there = done(self.builder.build_is_not_null(object, ""));
        self.when(is_there, |writer| {
            let count = writer.count_owners(object, -1, is_for_threads);
            let zero = count.get_type().const_zero();
            let is_last = writer.compare(IntPredicate::EQ, count, zero);
            writer.store(result, is_last);
            Some(())
        });
        self.load(result, bool.into()).into_int_value()
    }

    /// Calls a function of `runtime.c` that gives this type.
    pub(crate) fn runtime_as(
        &mut self,
        name: &str,
        args: &[BasicValueEnum<'c>],
        result: Option<BasicTypeEnum<'c>>,
    ) -> Option<BasicValueEnum<'c>> {
        let params = args.iter().map(|arg| arg.get_type().into());
        let params: Vec<BasicMetadataTypeEnum> = params.collect();
        let ty = match result {
            Some(result) => result.fn_type(&params, false),
            None => self.context.void_type().fn_type(&params, false),
        };
        let function = self.unit.module.get_function(name).unwrap_or_else(|| {
            let function = self.unit.module.add_function(name, ty, None);
            if name.starts_with("rob_panic") {
                for attribute in ["noreturn", "cold"] {
                    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id(attribute);
                    let attribute = self.context.create_enum_attribute(kind, 0);
                    function.add_attribute(AttributeLoc::Function, attribute);
                }
            }
            function
        });
        let args: Vec<BasicMetadataValueEnum> = args.iter().map(|arg| (*arg).into()).collect();
        let call = match function.get_type() == ty {
            true => self.builder.build_call(function, &args, ""),
            // A `native` function has the same name, such as `memcmp`, and other types.
            false => {
                let function = function.as_global_value().as_pointer_value();
                self.builder.build_indirect_call(ty, function, &args, "")
            }
        };
        done(call).try_as_basic_value().basic()
    }

    /// Calls a function of the standard library.
    pub(crate) fn built(
        &mut self,
        name: &str,
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let unit = self.layout(result).const_zero();
        if parts(name).0 == "File" {
            return self.file(parts(name).1, args, result);
        }
        match (parts(name).1, args) {
            ("get", [url]) if parts(name).0 == "Http" => self.http_get(url, result),
            ("arguments", []) if parts(name).0 == "System" => self.arguments(result),
            ("env", [wanted]) if parts(name).0 == "System" => self.env(wanted, result),
            (method, [args @ .., last]) if parts(name).0 == "Log" => self.log(method, args, last),
            ("new", [_, _]) if parts(name).0 == "LogLevel" => {
                let int = Type::Value(Ty::Prim(Prim::Int));
                self.plain_object(&[TEXT, int], args, result)
            }
            ("listen", [port, answer]) if parts(name).0 == "HttpServer" => {
                self.listen(port, answer, result)
            }
            ("new", [_, _, _, _, _]) if parts(name).0 == "HttpRequest" => {
                self.plain_object(&[TEXT; 5], args, result)
            }
            ("new", [_, _, _, _]) if parts(name).0 == "HttpResponse" => {
                let int = Type::Value(Ty::Prim(Prim::Int));
                self.plain_object(&[int, TEXT, TEXT, TEXT], args, result)
            }
            (method @ ("parts" | "param" | "header"), _) if parts(name).0 == "HttpRequest" => {
                self.request(method, args, result)
            }
            ("readLine", []) => {
                let text = self.new_text();
                let bool = self.context.bool_type().into();
                let is_there = self.runtime_as("rob_read_line", &[text.into()], Some(bool))?;
                let line = self.load(text, self.layout(&TEXT));
                Some(self.some_if(is_there.into_int_value(), line, result))
            }
            ("at", [address]) if parts(name).0 == "Pointer" => {
                let long = Type::Value(Ty::Prim(Prim::Long));
                let address = self.operand(address, &long)?.into_int_value();
                let pointer = self.context.ptr_type(AddressSpace::default());
                Some(done(self.builder.build_int_to_ptr(address, pointer, "")).into())
            }
            ("print", [text]) => {
                let (text, _) = self.address(text)?;
                self.runtime("rob_print", &[text.into()]);
                Some(unit)
            }
            ("println", [text]) => {
                let (text, _) = self.address(text)?;
                self.runtime("rob_print_line", &[text.into()]);
                Some(unit)
            }
            ("printError", [text]) => {
                let (text, _) = self.address(text)?;
                self.runtime("rob_print_error", &[text.into()]);
                Some(unit)
            }
            ("panic", [message]) => {
                let (message, _) = self.address(message)?;
                self.panic_with(message);
                // Nothing runs after, but the block needs an end.
                let after = self.new_block("never");
                self.builder.position_at_end(after);
                Some(unit)
            }
            ("assert", [test, message @ ..]) => {
                let test = self.operand(test, &Type::Value(Ty::Prim(Prim::Bool)))?;
                let is_wrong = done(self.builder.build_not(test.into_int_value(), ""));
                let default = Operand::Text("an 'assert' is false".to_owned());
                let (message, _) = self.address(message.first().unwrap_or(&default))?;
                let (wrong, right) = (self.new_block("panic"), self.new_block("ok"));
                self.branch(is_wrong, wrong, right);
                self.builder.position_at_end(wrong);
                self.panic_with(message);
                self.builder.position_at_end(right);
                Some(unit)
            }
            ("empty", []) if element(result).is_some() => Some(unit),
            ("filled", [value]) if array(result).is_some() => self.array_filled(value, result),
            ("filled", [size, value]) if element(result).is_some() => {
                self.list_filled(size, value, result)
            }
            ("of", items) if array(result).is_some() => self.array_of(items, result),
            ("of", items) if element(result).is_some() => self.list_of(items, result),
            ("new", [message]) if matches!(parts(name).0, "IoError" | "HttpError") => {
                let message = self.operand(message, &TEXT)?;
                let error = self.layout(result).into_struct_type().get_undef();
                let error = self.builder.build_insert_value(error, message, 0, "");
                Some(done(error).into_struct_value().into())
            }
            ("new", [value]) if cell(result).or(atomic(result)).is_some() => {
                self.operand(value, &cell(result).or(atomic(result))?)
            }
            ("new", [value]) if mutex(result).is_some() => self.new_mutex(value, &mutex(result)?),
            ("spawn", [work]) => self.spawn(work, result),
            _ => match self.method(name, args, result) {
                Some(value) => Some(value),
                None => self.unsupported(&format!("'{name}'")),
            },
        }
    }

    /// A method that every type can have, or one of a plain value.
    fn method(
        &mut self,
        name: &str,
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let (owner, method) = parts(name);
        let (this, others) = args.split_first()?;
        let (address, ty) = match this {
            // It has the type that the name of the method gives.
            Operand::Literal(_) => {
                let prim = Prim::ALL.iter().find(|prim| prim.name() == owner)?;
                let ty = Type::Value(Ty::Prim(*prim));
                let value = self.operand(this, &ty)?;
                (self.fixed(value), ty)
            }
            _ => {
                let (address, ty) = self.address(this)?;
                (self.remembered(this, method).unwrap_or(address), ty)
            }
        };
        let layout = self.layout(result);
        if let Some(content) = cell(&ty) {
            return self.cell_method(method, address, &content, others, result);
        }
        if let Some(content) = mutex(&ty) {
            return self.mutex_method(method, address, &content, others, result);
        }
        if let Some(content) = atomic(&ty) {
            return self.atomic_method(method, address, &content, others, result);
        }
        if task(&ty).is_some() {
            return self.join(address, &ty);
        }
        if let Type::Value(Ty::Weak(object)) = &ty {
            if (method, others) == ("get", &[]) {
                return self.read_weak(address, &Type::Value((**object).clone()), result);
            }
        }
        match (method, others) {
            ("map" | "flatMap" | "filter", [lambda]) if content(&ty).is_some() => {
                self.option_method(method, address, &ty, lambda, result)
            }
            ("clone", []) => self.clone(address, &ty),
            ("toString", []) => {
                let text = self.new_text();
                self.add_text(text, address, &ty)?;
                Some(self.load(text, layout))
            }
            ("hash", []) => {
                let hash = self.memory(layout, "");
                self.store(hash, layout.const_zero());
                self.hash(hash, address, &ty)?;
                Some(self.load(hash, layout))
            }
            ("equals", [other]) => {
                let other = self.other(other, &ty)?;
                Some(self.equal(address, other, &ty)?.into())
            }
            ("compareTo", [other]) => {
                let other = self.other(other, &ty)?;
                if ty == TEXT {
                    return Some(self.order(address, other)?.into());
                }
                let layout = self.layout(&ty);
                let (a, b) = (self.load(address, layout), self.load(other, layout));
                self.compare_plain(a, b)
            }
            _ if element(&ty).is_some() => self.list_method(method, address, &ty, others, result),
            _ if ty == TEXT => self.text_method(method, address, others, result),
            ("toChar", []) => {
                let value = self.load(address, self.layout(&ty)).into_int_value();
                self.check_char(value);
                Some(value.into())
            }
            (_, []) if method.starts_with("to") => match ty {
                Type::Value(Ty::Prim(prim)) if prim != Prim::String => {
                    let value = self.load(address, self.layout(&ty));
                    match prim {
                        Prim::Char if method != "toInt" => {
                            self.plain_method(method, value, &ty, others, result)
                        }
                        _ => self.number(value, layout),
                    }
                }
                _ => None,
            },
            _ => {
                let value = self.load(address, self.layout(&ty));
                self.plain_method(method, value, &ty, others, result)
            }
        }
    }

    /// One more owner of the object behind a `weak` handle, if it still has one. The number of owners
    /// is 0 as soon as the last one leaves, even if the object waits for its end.
    fn read_weak(
        &mut self,
        address: PointerValue<'c>,
        object: &Type,
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let layout = self.layout(result);
        let found = self.memory(layout, "");
        self.store(found, layout.const_zero());
        let place = self.shared_object(address, object);
        let is_there = self.join_owners(place, self.unit.is_for_threads(object))?;
        self.when(is_there, |writer| {
            let handle = writer.load(address, writer.layout(&content(result)?));
            let some = writer.some(handle, result);
            writer.store(found, some);
            Some(())
        })?;
        Some(self.load(found, layout))
    }

    /// A `Cell` is its content. It can change through a `shared` handle.
    fn cell_method(
        &mut self,
        method: &str,
        address: PointerValue<'c>,
        content: &Type,
        others: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        match (method, others) {
            ("get", []) => self.clone(address, content),
            ("getMut", []) => self.adapt(address, content, result, false),
            ("set", [value]) => {
                let value = self.operand(value, content)?;
                let layout = self.layout(content);
                let old = self.memory(layout, "");
                self.store(old, self.load(address, layout));
                self.store(address, value);
                // At the end: it can contain the last handle of the cell.
                self.drop(old, content, &[])?;
                Some(self.layout(result).const_zero())
            }
            _ => None,
        }
    }

    /// The second value of a comparison, of the same type as the first one.
    pub(crate) fn other(&mut self, operand: &Operand, ty: &Type) -> Option<PointerValue<'c>> {
        match operand {
            Operand::Literal(_) | Operand::None => {
                let value = self.operand(operand, ty)?;
                Some(self.fixed(value))
            }
            _ => Some(self.address(operand)?.0),
        }
    }

    /// -1, 0 or 1. `NaN` is the same as everything.
    pub(crate) fn compare_plain(
        &mut self,
        a: BasicValueEnum<'c>,
        b: BasicValueEnum<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let builder = &self.builder;
        let (more, less) = match (a, b) {
            (BasicValueEnum::IntValue(a), BasicValueEnum::IntValue(b)) => (
                self.compare(IntPredicate::SGT, a, b),
                self.compare(IntPredicate::SLT, a, b),
            ),
            (BasicValueEnum::FloatValue(a), BasicValueEnum::FloatValue(b)) => (
                done(builder.build_float_compare(FloatPredicate::OGT, a, b, "")),
                done(builder.build_float_compare(FloatPredicate::OLT, a, b, "")),
            ),
            _ => return None,
        };
        let int = self.context.i32_type();
        let more = done(builder.build_int_z_extend(more, int, ""));
        let less = done(builder.build_int_z_extend(less, int, ""));
        Some(done(builder.build_int_sub(more, less, "")).into())
    }

    /// Between numbers. A smaller integer keeps the last bits, and a real number that does not fit
    /// becomes the closest integer.
    fn number(
        &mut self,
        value: BasicValueEnum<'c>,
        to: BasicTypeEnum<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let builder = &self.builder;
        Some(match (value, to) {
            (BasicValueEnum::IntValue(value), BasicTypeEnum::IntType(to)) => {
                done(builder.build_int_cast_sign_flag(value, to, true, "")).into()
            }
            (BasicValueEnum::IntValue(value), BasicTypeEnum::FloatType(to)) => {
                done(builder.build_signed_int_to_float(value, to, "")).into()
            }
            (BasicValueEnum::FloatValue(value), BasicTypeEnum::FloatType(to)) => {
                done(builder.build_float_cast(value, to, "")).into()
            }
            (BasicValueEnum::FloatValue(value), BasicTypeEnum::IntType(_)) => {
                self.truncated(value, to)?
            }
            _ => return None,
        })
    }

    fn truncated(
        &mut self,
        value: FloatValue<'c>,
        to: BasicTypeEnum<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let function = Intrinsic::find("llvm.fptosi.sat").expect("LLVM has this function");
        let function =
            function.get_declaration(&self.unit.module, &[to, value.get_type().into()])?;
        let call = done(self.builder.build_call(function, &[value.into()], ""));
        call.try_as_basic_value().basic()
    }

    /// The numbers from 0xD800 to 0xDFFF are not characters, nor those after 0x10FFFF.
    fn check_char(&mut self, value: IntValue<'c>) {
        let number = |value| self.context.i32_type().const_int(value, false);
        let is_large = self.compare(IntPredicate::UGT, value, number(0x0010_FFFF));
        let from = done(self.builder.build_int_sub(value, number(0xD800), ""));
        let is_half = self.compare(IntPredicate::ULT, from, number(0x800));
        let is_wrong = done(self.builder.build_or(is_large, is_half, ""));
        self.panic_if(is_wrong, "this number is not a character");
    }
}
