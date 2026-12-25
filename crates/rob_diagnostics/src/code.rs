/// Declares the codes, and lists them in [`Code::ALL`].
macro_rules! codes {
    ($($name:ident = $code:literal, $title:literal;)*) => {
        /// A stable error code. Once released, a code keeps its meaning and is never reused.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Code {
            $($name,)*
        }

        impl Code {
            pub const ALL: &'static [Code] = &[$(Code::$name,)*];

            pub fn as_str(self) -> &'static str {
                match self {
                    $(Code::$name => $code,)*
                }
            }

            /// A short description of the kind of problem.
            pub fn title(self) -> &'static str {
                match self {
                    $(Code::$name => $title,)*
                }
            }
        }
    };
}

codes! {
    // E00xx: characters and literals
    UnexpectedCharacter = "E0001", "Unexpected character";
    InvalidNumber = "E0002", "Invalid number";
    NumberTooLarge = "E0003", "Number too large";
    InvalidCharLiteral = "E0004", "Invalid character literal";
    InvalidEscape = "E0005", "Invalid escape sequence";
    LoneDollar = "E0006", "`$` without an interpolation";
    UnterminatedString = "E0007", "String never closed";
    UnterminatedInterpolation = "E0008", "Interpolation never closed";
    UnterminatedComment = "E0009", "Comment never closed";
    InterpolationTooDeep = "E0010", "Strings nested too deeply";

    // E01xx: syntax
    Expected = "E0101", "Something else was expected";
    InvalidAssignmentTarget = "E0102", "Invalid assignment target";
    NotChainable = "E0103", "Operator that cannot be chained";
    MissingElse = "E0104", "`if` used as a value without `else`";
    TryWithoutHandler = "E0105", "`try` block without `catch` or `finally`";
    TryBlockAsValue = "E0106", "`try` block used as a value";
    InterpolatedPattern = "E0107", "Interpolation in a pattern";
    ConflictingModifiers = "E0108", "Conflicting modifiers";
    ReceiverModeOutsideType = "E0109", "`mut fun` or `move fun` outside a type";
    ConstantWithoutValue = "E0110", "Constant without a value";
    NestedType = "E0111", "Nested type";
    ImportAfterDeclaration = "E0112", "Import after a declaration";
    LocalDeclaration = "E0113", "Declaration inside a function";
    TooDeep = "E0114", "Code nested too deeply";
    ForeignSyntax = "E0115", "Syntax from another language";

    // E02xx: names
    UnknownName = "E0201", "Unknown name";
    UnknownType = "E0202", "Unknown type";
    UnknownVariant = "E0203", "Unknown variant";
    DuplicateName = "E0204", "Name declared twice";
    HiddenLocal = "E0205", "Local that hides another local";
    OutsideType = "E0206", "`this`, `super` or `This` outside a type";
    UnknownViewSource = "E0207", "`view` of something that is not a parameter";
}
