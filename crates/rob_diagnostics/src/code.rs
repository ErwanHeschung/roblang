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
    RepeatedModifier = "E0108", "Modifier written twice";
    ReceiverModeOutsideType = "E0109", "`mut fun` or `move fun` outside a type";
    ConstantWithoutValue = "E0110", "Constant without a value";
    NestedType = "E0111", "Nested type";
    ImportAfterDeclaration = "E0112", "Import after a declaration";
    LocalDeclaration = "E0113", "Declaration inside a function";
    TooDeep = "E0114", "Code nested too deeply";
    ForeignSyntax = "E0115", "Syntax from another language";
    MisplacedYield = "E0116", "`yield` outside a function that yields";
    EmptyRange = "E0117", "Empty range in a pattern";
    OtherSpelling = "E0118", "Written another way in Rob";

    // E02xx: names
    UnknownName = "E0201", "Unknown name";
    UnknownType = "E0202", "Unknown type";
    UnknownVariant = "E0203", "Unknown variant";
    DuplicateName = "E0204", "Name declared twice";
    OutsideType = "E0205", "`this`, `super` or `This` outside a type";
    UnknownViewSource = "E0206", "`view` of something that is not a parameter";
    WrongImport = "E0207", "Import or package that matches no file";
    NameInPatterns = "E0208", "Name in one of several patterns";
    OutsideLoop = "E0209", "`break` or `continue` outside a loop";

    // E03xx: types
    TypeMismatch = "E0301", "Wrong type";
    InvalidOperands = "E0302", "Operator applied to the wrong types";
    LiteralOutOfRange = "E0303", "Number that does not fit in its type";
    MissingReturn = "E0304", "Function that can end without a value";
    WrongArguments = "E0305", "Missing or extra arguments";
    NoOverload = "E0306", "No overload accepts the arguments";
    AmbiguousCall = "E0307", "Several overloads accept the arguments";
    NotCallable = "E0308", "Call of something that is not a function";
    NotOptional = "E0309", "`?:` on a value that always exists";
    NoSuchElement = "E0310", "Unknown element of a tuple";
    InvalidCast = "E0311", "`as` between primitive types";
    NotMutable = "E0312", "Change of a value that is not `mut`";
    UnknownMember = "E0313", "Unknown member";
    StaticAccess = "E0314", "Static member used on an object, or the opposite";
    PrivateMember = "E0315", "Private member used outside its type";
    InvalidSupertype = "E0316", "Type that cannot be inherited";
    MissingMethod = "E0317", "Inherited method that must be written";
    InvalidOverride = "E0318", "Method that does not match the one it redefines";
    InvalidBody = "E0319", "Method without a body, or abstract method with one";
    UnsatisfiedBound = "E0320", "Type that does not implement the interface needed";
    UnknownTypeArgument = "E0321", "Type argument that must be written";
    InfiniteVersions = "E0322", "Generic code that needs an infinite number of versions";
    GenericDispatch = "E0323", "Generic method called through an interface";
    IncompleteMatch = "E0324", "`match` that forgets a case";
    MissingValue = "E0325", "Variable or field without a value";
    MutableStatic = "E0326", "`static mut` field whose type is not `Copy`";
    EndlessType = "E0327", "Type that contains itself";
    ReplacedObject = "E0328", "Object that could be replaced by one of another class";
    SameClass = "E0329", "Method that needs two objects of the same class";
    WrongTry = "E0330", "Missing or useless `try`";
    UncaughtError = "E0331", "Error that nobody catches or declares";
    UselessCatch = "E0332", "`catch` that is never used";
    MissingHash = "E0333", "`equals` written without `hash`";
    WrongYield = "E0334", "Wrong use of a function that yields";
    WrongAwait = "E0335", "Missing or misplaced `await`";
    WrongDrop = "E0336", "Wrong use of `Droppable`";
    WrongNative = "E0337", "Wrong `native` function";
    WrongParallel = "E0338", "Wrong use of a parallel loop";

    // E04xx: ownership
    UseAfterMove = "E0401", "Use of a value that was moved";
    NotOwned = "E0402", "Value given away by someone who does not own it";
    WrongMove = "E0403", "Missing or useless `move`";
    NotRefilled = "E0404", "Value taken from the caller and not replaced";
    LambdaWithoutMove = "E0405", "Lambda that is kept, and must be `move`";
    WrongMut = "E0406", "Missing or useless `mut`";
    Conflict = "E0407", "Value changed and used at the same time";
    BrokenView = "E0408", "Value changed while a view still reads it";
    ViewTooLong = "E0409", "View that lasts longer than its value";
    WrongSource = "E0410", "Missing or wrong source of a returned view";
    StoredView = "E0411", "View written where a value is stored";
    KeptContent = "E0412", "Content of a `Cell` or a `Mutex` that is kept";
    CellConflict = "E0413", "`Cell` or `Mutex` used while its content is lent";
    ThreadConflict = "E0414", "Value that threads cannot share";
    TurnConflict = "E0415", "Value that several turns of a parallel loop use";
}
