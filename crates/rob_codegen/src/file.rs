//! Files and web pages.

use inkwell::values::{BasicValue, BasicValueEnum, PointerValue};
use rob_mir::{Operand, Type};
use rob_types::Ty;

use crate::function::{done, Writer};
use crate::layout::content;
use crate::value::TEXT;

impl<'c> Writer<'c, '_> {
    /// Calls a method of `File`. Those that can fail also give whether they did, and the error.
    pub(crate) fn file(
        &mut self,
        method: &str,
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let (this, others) = args.split_first()?;
        let (this, ty) = self.address(this)?;
        let layout = self.layout(result);
        let place = self.memory(layout, "");
        self.store(place, layout.const_zero());
        let error = self.new_text();
        let file = match ty == TEXT {
            // The path.
            true => this.into(),
            false => self.load(this, self.layout(&ty)),
        };
        let bool = self.context.bool_type();
        let mut values = vec![file];
        let name = match (method, others) {
            ("exists", []) => {
                return self.runtime_as("rob_file_exists", &values, Some(bool.into()));
            }
            ("delete", []) => "rob_file_delete",
            ("create" | "append" | "open", []) => {
                let mode = match method {
                    "create" => "w",
                    "append" => "a",
                    _ => "r",
                };
                let mode = u64::from(mode.as_bytes()[0]);
                values.push(self.context.i32_type().const_int(mode, false).into());
                values.push(place.into());
                "rob_file_open"
            }
            ("write" | "writeLine", [text]) => {
                let (text, _) = self.address(text)?;
                values.push(text.into());
                let is_line = u64::from(method == "writeLine");
                values.push(bool.const_int(is_line, false).into());
                "rob_file_write"
            }
            ("flush", []) => "rob_file_flush",
            ("readLine", []) => return self.file_line(file, error, result),
            ("lines", []) => {
                values.push(place.into());
                "rob_file_lines"
            }
            ("readAll", []) => {
                values.push(place.into());
                "rob_file_read"
            }
            _ => return self.unsupported(&format!("'File.{method}'")),
        };
        values.push(error.into());
        let is_right = self.runtime_as(name, &values, Some(bool.into()))?;
        let value = self.load(place, layout);
        self.or_failed(is_right, value, error, result, "IoError")
    }

    /// Reads a web page.
    pub(crate) fn http_get(&mut self, url: &Operand, result: &Type) -> Option<BasicValueEnum<'c>> {
        let (url, _) = self.address(url)?;
        let (page, error) = (self.new_text(), self.new_text());
        let bool = self.context.bool_type().into();
        let args = [url.into(), page.into(), error.into()];
        let is_right = self.runtime_as("rob_http_get", &args, Some(bool))?;
        let page = self.load(page, self.layout(&TEXT));
        self.or_failed(is_right, page, error, result, "HttpError")
    }

    /// `None` at the end of the file.
    fn file_line(
        &mut self,
        file: BasicValueEnum<'c>,
        error: PointerValue<'c>,
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let bool = self.context.bool_type();
        let is_there = self.memory(bool.into(), "");
        self.store(is_there, bool.const_zero());
        let line = self.new_text();
        let args = [file, line.into(), is_there.into(), error.into()];
        let is_right = self.runtime_as("rob_file_line", &args, Some(bool.into()))?;
        let is_there = self.load(is_there, bool.into()).into_int_value();
        let line = self.load(line, self.layout(&content(result)?));
        let value = self.some_if(is_there, line, result);
        self.or_failed(is_right, value, error, result, "IoError")
    }

    /// What a function gives when it throws a class of the standard library that only has a message.
    pub(crate) fn or_failed(
        &mut self,
        is_right: BasicValueEnum<'c>,
        value: BasicValueEnum<'c>,
        message: PointerValue<'c>,
        result: &Type,
        class: &str,
    ) -> Option<BasicValueEnum<'c>> {
        let thrown = Ty::Named {
            name: class.to_owned(),
            decl: rob_resolve::std_type(class)?,
            args: Vec::new(),
        };
        let layout = self.layout(&Type::Value(thrown.clone()));
        let message = self.load(message, self.layout(&TEXT));
        let error = layout.into_struct_type().get_undef();
        let error = done(self.builder.build_insert_value(error, message, 0, ""));
        let failed = done(self.builder.build_not(is_right.into_int_value(), ""));
        let whole = self.unit.result(result, Some(&thrown));
        let mut whole = whole.ok()?.into_struct_type().get_undef();
        let parts = [failed.into(), value, error.as_basic_value_enum()];
        for (index, part) in (0..).zip(parts) {
            let filled = self.builder.build_insert_value(whole, part, index, "");
            whole = done(filled).into_struct_value();
        }
        Some(whole.into())
    }
}
