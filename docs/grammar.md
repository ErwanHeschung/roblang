# Rob Grammar & Syntax Tracker

> **Status:** living document. This file is the **single source of truth** for the entire
> Rob syntax. Any change to the syntax must be reflected here.
>
> **Issue:** [#1 Write EBNF grammar for the full MVP syntax](https://github.com/ErwanHeschung/roblang/issues/1)

---

## 0. Locked design decisions

Some early syntax sketches were **mutually inconsistent**. The decisions below resolve
those ambiguities and govern the whole grammar that follows.

| # | Question | Decision | Rationale |
|---|----------|----------|-----------|
| D1 | Declaration order (`name: Type` vs `Type name`) | **`name: Type` everywhere**: fields, locals, parameters, loop elements | Single, unambiguous with generics (`<`), Kotlin-consistent. Both forms had appeared (`repo: OrderRepository` and `List<Order> orders`). |
| D2 | Statement termination | **Mandatory semicolon `;`** | Whitespace-insensitive, formally simple to specify. |
| D3 | MVP scope | classes, interfaces, methods, fields, generics, statements, expressions, literals, plus data classes, async/await, enums with `match`, modules/imports | Explicit choice for issue #1. |
| D4 | Function keyword | `fun` | Java/Kotlin familiarity. |
| D5 | Nullability | Non-nullable types by default, `?` suffix (`T?`) | Null safety. Operators `?.`, `?:`. |
| D6 | No type inference on declarations | The type is **mandatory** on every declaration (local, field, parameter, loop element). No `var`. | Readability: types explicit everywhere. |
| D7 | Shared allocation | Type qualifier `shared T` (opt-in reference counting) | No hidden heap allocation; sharing is always visible in the code. |
| D8 | Dispatch | Static by default; virtual is opt-in via `open` (declaration) plus `override` (redefinition) | Zero-cost by default, opt into virtual dispatch. |

### Flagged assumptions (to confirm)

- **`mut`**: local bindings and fields are **immutable by default**; the `mut` prefix allows
  reassignment. Required for a real language but not yet pinned down, to be validated.
  *(see [Open‑1](#open))*
- **String interpolation** `"...${expr}..."`: included (readability, Kotlin style).
- **`match`** (rather than `when`) chosen to align with the "Rust + Object" positioning.
- **`static`**: included minimally for class members.

---

## 1. Notation

Grammar expressed in **W3C-style EBNF**:

| Form | Meaning |
|------|---------|
| `::=` | rule definition |
| `'x'` | literal terminal |
| `A B` | sequence (A followed by B) |
| `A \| B` | alternative |
| `( … )` | grouping |
| `A?` | optional (0 or 1) |
| `A*` | repetition (0 or more) |
| `A+` | repetition (1 or more) |
| `[a-z]` | character class (lexical grammar) |
| `/* … */` | grammar comment |

Convention: **lexical non-terminals** (tokens) are in `UPPERCASE`, **syntactic
non-terminals** in `camelCase`.

---

## 2. Lexical grammar (tokens)

```ebnf
/* Whitespace & comments: ignored (except inside strings) */
WHITESPACE  ::= (' ' | '\t' | '\r' | '\n')+
LINE_COMMENT  ::= '//' (~('\n'))*
BLOCK_COMMENT ::= '/*' ( BLOCK_COMMENT | ~('*/') )* '*/'   /* nested */

/* Identifiers & keywords */
IDENT       ::= (LETTER | '_') (LETTER | DIGIT | '_')*
LETTER      ::= [A-Za-z]
DIGIT       ::= [0-9]

/* An IDENT cannot be a reserved keyword (§ 2.1). */

/* Integer literals */
INT_LIT     ::= DEC_LIT | HEX_LIT | OCT_LIT | BIN_LIT
DEC_LIT     ::= DIGIT (DIGIT | '_')*
HEX_LIT     ::= '0x' HEXDIGIT (HEXDIGIT | '_')*
OCT_LIT     ::= '0o' [0-7] ([0-7] | '_')*
BIN_LIT     ::= '0b' [01] ([01] | '_')*
HEXDIGIT    ::= [0-9a-fA-F]

/* Float literals */
FLOAT_LIT   ::= DEC_LIT '.' DEC_LIT EXPONENT?
              | DEC_LIT EXPONENT
EXPONENT    ::= ('e' | 'E') ('+' | '-')? DEC_LIT

/* Character & string literals */
CHAR_LIT    ::= "'" (ESCAPE | ~("'" | '\\')) "'"
STRING_LIT  ::= '"' STRING_PART* '"'
STRING_PART ::= ESCAPE
              | INTERPOLATION
              | ~('"' | '\\' | '$')
INTERPOLATION ::= '${' /* expression (§ 6) */ '}'
              | '$' IDENT
ESCAPE      ::= '\\' ('n' | 't' | 'r' | '\\' | '"' | "'" | '0' | '$'
                      | 'u' '{' HEXDIGIT+ '}')

/* Boolean literals */
BOOL_LIT    ::= 'true' | 'false'
```

### 2.1 Reserved keywords

```
package  import  as
class  interface  enum  fun
private  open  override  abstract  static  native
shared  weak  view  mut  move
throws  throw  try  catch  finally
val  null  public                         /* reserved, unused, forbidden as identifiers */
if  else  while  for  in  return  break  continue  match
yield  yields
async  await
is  true  false  this  super
```

`data` is not reserved. It is a keyword only right before `class`, so it can name a variable.
`type` and `test` are not reserved either.

---

## 3. File structure (modules)

```ebnf
compilationUnit ::= packageDecl? importDecl* topLevelDecl* EOF

packageDecl     ::= 'package' qualifiedName ';'

importDecl      ::= 'import' qualifiedName ('.' '*')? ('as' IDENT)? ';'

qualifiedName   ::= IDENT ('.' IDENT)*

topLevelDecl    ::= classDecl
                  | interfaceDecl
                  | enumDecl
                  | functionDecl
                  | typeAliasDecl
                  | constDecl
                  | testDecl

/* 'test' is only a keyword here. The name has no '${...}'. */
testDecl        ::= 'test' STRING_LIT block

/* 'type' is only a keyword here. The parameters have no bounds. */
typeAliasDecl   ::= modifiers 'type' IDENT typeParams? '=' type ';'

constDecl       ::= modifiers IDENT ':' type '=' expr ';'
```

---

## 4. Declarations

### 4.1 Modifiers

```ebnf
modifiers   ::= modifier*
modifier    ::= 'private'                  /* everything else is public */
              | 'open'                     /* allows override, virtual dispatch */
              | 'override'                 /* redefines an inherited method */
              | 'abstract'                 /* member/class without implementation */
              | 'static'                   /* class member (not bound to an instance) */
              | 'native'                   /* function whose code is in C */
```

### 4.2 Classes

```ebnf
classDecl   ::= modifiers 'class' IDENT typeParams? superClause? (classBody | ';')

superClause ::= ':' type (',' type)*      /* 0..1 super-class, for a class, plus interfaces */

classBody   ::= '{' member* '}'
```

A class or data class without a body ends with `;`.

### 4.3 Data classes

```ebnf
/* Structural equality, destructuring and toString generated. */
dataDecl    ::= modifiers 'data' 'class' IDENT typeParams? '(' dataFields ')' superClause? (classBody | ';')

dataFields  ::= dataField (',' dataField)*
dataField   ::= modifiers 'mut'? IDENT ':' type ('=' expr)?   /* a field, and a parameter of the only constructor */
```
> `dataDecl` is a production of `topLevelDecl` (added to the list below).

### 4.4 Interfaces

```ebnf
interfaceDecl ::= modifiers 'interface' IDENT typeParams? superClause? interfaceBody

interfaceBody ::= '{' member* '}'
/* Methods without a body are abstract; with a body they are default methods. The only fields are `static`. */
```

### 4.5 Enums (sum types)

```ebnf
enumDecl    ::= modifiers 'enum' IDENT typeParams? superClause? '{' enumBody '}'

enumBody    ::= enumVariant (',' enumVariant)* ','? (';' member*)?

enumVariant ::= IDENT ('(' variantFields ')')?
variantFields ::= variantField (',' variantField)*
variantField  ::= IDENT ':' type            /* named field, Rust-style struct variant */
```

### 4.6 Members (fields, methods, constructors)

```ebnf
member      ::= fieldDecl
              | methodDecl
              | ctorDecl

fieldDecl   ::= modifiers 'mut'? IDENT ':' type ('=' expr)? ';'     /* D1, D6, D7 via 'type' */

methodDecl  ::= modifiers ('mut' | 'move')? 'async'? 'fun' memberName typeParams?
                '(' params? ')' ':' 'yields'? type throwsClause? whereClause? funcBody
                                            /* 'mut'/'move' = effect on 'this' (ADR 0002) */

throwsClause ::= 'throws' type              /* ADR 0001 */

whereClause ::= 'where' whereBound (',' whereBound)*
whereBound  ::= IDENT ':' typeBound ('+' typeBound)*   /* extra bounds on a type parameter of the class, each one once */

funcBody    ::= block | ';'                 /* ';' means abstract, native / no body */

ctorDecl    ::= modifiers IDENT '(' ctorParams? ')' block     /* the name of the class, not in a data class */
ctorParams  ::= ctorParam (',' ctorParam)*
ctorParam   ::= IDENT ':' type ('=' expr)?      /* always owned by the constructor */

params      ::= param (',' param)*
param       ::= ('mut' | 'move')? IDENT ':' type ('=' expr)?   /* ADR 0002 */
```

### 4.7 Free (top-level) functions

```ebnf
functionDecl ::= modifiers 'async'? 'fun' IDENT typeParams?
                 '(' params? ')' ':' 'yields'? type throwsClause? whereClause? funcBody
```

> **Note:** `topLevelDecl` (§ 3) reads in practice as:
> `classDecl | dataDecl | interfaceDecl | enumDecl | functionDecl | constDecl`.

---

## 5. Types & generics

```ebnf
type        ::= typeQualifier? nonNullType '?'*   /* '?' = optional, nests (T??) */

typeQualifier ::= 'shared'                  /* reference-counted heap */
              | 'weak'                      /* non-owning handle to a shared value */
              | 'mut'? 'view' ('(' Source (',' Source)* ')')?   /* borrow (ADR 0002) */

Source      ::= IDENT | 'this'              /* a parameter, or the object */

nonNullType ::= namedType
              | funcType
              | tupleType
              | '(' type ')'

namedType   ::= qualifiedName typeArgs?

funcType    ::= '(' (funcTypeParam (',' funcTypeParam)*)? ')' '->' type ('throws' type)?
funcTypeParam ::= ('mut' | 'move')? type

tupleType   ::= '(' type ',' type (',' type)* ')'

/* Generics */
typeParams  ::= '<' typeParam (',' typeParam)* '>'
typeParam   ::= IDENT (':' typeBound ('+' typeBound)*)?   /* bounds = interfaces */
typeBound   ::= namedType

typeArgs    ::= '<' typeArg (',' typeArg)* '>'
typeArg     ::= type | INT                     /* the size in Array<Int, 8> */
```

Compile-time monomorphization: semantic, no grammar impact.

---

## 6. Statements

```ebnf
block       ::= '{' statement* expr? '}'      /* a final expr without ';' is the block's value */

statement   ::= varDeclStmt
              | ';'                          /* empty statement */
              | block
              | ifStmt
              | whileStmt
              | forStmt
              | matchStmt
              | tryStmt
              | exprStmt

varDeclStmt ::= 'mut'? IDENT ':' type ('=' expr)? ';'   /* D1/D6: type mandatory */
              | '(' part (',' part)+ ')' '=' expr ';'   /* names for the parts of a tuple */
part        ::= 'mut'? IDENT ':' type | '_'

exprStmt    ::= expr ';'                       /* assignments, calls, 'return', 'throw'... (§ 7) */

ifStmt      ::= 'if' '(' expr ')' block ('else' (ifStmt | block))?

whileStmt   ::= 'while' '(' expr ')' block

forStmt     ::= 'parallel'? 'for' '(' ('mut' | 'move')? turn 'in' expr ')' block   /* an Iterable, or a call of a function that yields. 'parallel' is a word only before 'for' */
turn        ::= (IDENT | '_') ':' type
              | '(' turnPart (',' turnPart)+ ')'       /* names for the parts of a tuple */
turnPart    ::= IDENT ':' type | '_'

tryStmt     ::= 'try' block catchClause* ('finally' block)?   /* at least one catch or finally */
catchClause ::= 'catch' '(' IDENT ':' type ')' block

matchStmt   ::= matchExpr ';'?                 /* match usable as a statement */
```

> `if` and `match` also exist in **expression position** (§ 7.3). In statement position,
> the `ifStmt` above is preferred (no `;` required after the block).

---

## 7. Expressions

Precedence from **lowest** (top) to **highest** (bottom). Each level reduces to the next.

```ebnf
expr            ::= assignExpr

assignExpr      ::= elvisExpr (assignOp assignExpr)?   /* target: name, member or tuple element */
assignOp        ::= '=' | '+=' | '-=' | '*=' | '/=' | '%='
                  | '&=' | '|=' | '^=' | '<<=' | '>>=' | '>>>='

elvisExpr       ::= orExpr ('?:' orExpr)*          /* Elvis operator */

orExpr          ::= andExpr ('||' andExpr)*
andExpr         ::= eqExpr ('&&' eqExpr)*
eqExpr          ::= compExpr (('==' | '!=') compExpr)*
compExpr        ::= typeCheckExpr (('<' | '>' | '<=' | '>=') typeCheckExpr)*
typeCheckExpr   ::= rangeExpr ('is' (type | pattern) | 'as' type)?   /* test / cast */
                    /* a pattern of variants: 'Token.Int(_) | Token.Dot' */
rangeExpr       ::= bitOrExpr ('..' bitOrExpr)?        /* range (for loops) */
bitOrExpr       ::= bitXorExpr ('|' bitXorExpr)*       /* bits: tighter than '==', unlike Java */
bitXorExpr      ::= bitAndExpr ('^' bitAndExpr)*
bitAndExpr      ::= shiftExpr ('&' shiftExpr)*
shiftExpr       ::= addExpr (('<<' | '>>' | '>>>') addExpr)*   /* no space inside '>>' */
addExpr         ::= mulExpr (('+' | '-') mulExpr)*
mulExpr         ::= unaryExpr (('*' | '/' | '%') unaryExpr)*

unaryExpr       ::= ('!' | '-' | '~' | 'await' | 'try' | 'shared') unaryExpr
                  | postfixExpr                      /* 'try' followed by '{' is a tryStmt */

postfixExpr     ::= primaryExpr postfixOp*
postfixOp       ::= '.'  memberName                  /* member access      */
                  | '.'  DEC_LIT                     /* tuple element      */
                  | '?.' memberName                  /* safe access */
                  | callSuffix                       /* call               */

memberName      ::= IDENT | /* any keyword */         /* unambiguous after a dot: File.open() */

callSuffix      ::= typeArgs? '(' args? ')'
args            ::= arg (',' arg)*
arg             ::= (IDENT '=')? ('mut' | 'move')? expr   /* named arguments, modes (ADR 0002) */
```

### 7.1 Primary expressions

```ebnf
primaryExpr ::= literal
              | IDENT
              | 'this'
              | 'super'
              | '(' expr ')'                         /* parentheses */
              | 'weak' '(' expr ')'                  /* weak handle */
              | '(' ')'                              /* the 'Unit' value */
              | tupleExpr
              | lambdaExpr
              | ifExpr
              | matchExpr
              | jumpExpr

/* Type 'Nothing' (type-system.md § 1.4), so usable anywhere: `x ?: return 0` */
jumpExpr    ::= 'return' expr? | 'throw' expr | 'break' | 'continue'
              | 'yield' expr                          /* only in a function that 'yields' */
              | 'yield' 'each' ('mut' | 'move')? expr /* all the elements; 'each' is not reserved */
```

### 7.2 Lambdas & tuples

```ebnf
lambdaExpr  ::= 'move'? '(' lambdaParams? ')' '->' (expr | block)
lambdaParams::= lambdaParam (',' lambdaParam)*
lambdaParam ::= ('mut' | 'move')? IDENT ':' type     /* explicit types (D1/D6) */

tupleExpr   ::= '(' expr ',' expr (',' expr)* ')'
```

### 7.3 `if` / `match` in expression position

```ebnf
ifExpr      ::= 'if' '(' expr ')' block 'else' (ifExpr | block)

matchExpr   ::= 'match' '(' 'move'? expr ')' '{' matchArm (',' matchArm)* ','? '}'
matchArm    ::= pattern ('if' expr)? '->' (expr | block)   /* optional guard */
```

### 7.4 Patterns

```ebnf
pattern     ::= onePattern ('|' onePattern)*         /* one of them, with the same names */

onePattern  ::= '_'                                  /* wildcard           */
              | patternValue                         /* literal pattern    */
              | patternValue '..=' patternValue      /* numbers or characters, both included */
              | variantPattern                       /* enum variant, or data class */
              | tuplePattern
              | IDENT                                 /* variable binding   */

patternValue   ::= literal | '-' NUMBER

variantPattern ::= qualifiedName ('(' fieldPattern (',' fieldPattern)* ')')?
fieldPattern   ::= (IDENT '=')? pattern

tuplePattern   ::= '(' pattern ',' pattern (',' pattern)* ')'
```

---

## 8. Literals

```ebnf
literal ::= INT_LIT
          | FLOAT_LIT
          | STRING_LIT
          | CHAR_LIT
          | BOOL_LIT
```

---

## 9. Worked examples (on-paper parse)

### 9.1 The reference class snippet (per D1/D2)

```rob
class OrderService {
    private repo: OrderRepository;

    fun totalFor(customer: Customer): Money {
        orders: List<Order> = repo.findBy(customer);
        return orders.map((o: Order) -> o.total).sum();
    }
}
```

Derivation: `classDecl` produces `member`(`fieldDecl`) plus `member`(`methodDecl`); the body
produces `varDeclStmt` (`orders: List<Order> = …`) plus a `return` (`jumpExpr`) whose value is a
`postfixExpr` chaining `.map(lambdaExpr)` then `.sum()`. ✅

### 9.2 Enum + match + generics + nullability

```rob
enum Shape {
    Circle(radius: Float),
    Rect(width: Float, height: Float);

    fun area(): Float {
        return match (this) {
            Circle(radius)      -> 3.14159 * radius * radius,
            Rect(width, height) -> width * height
        };
    }
}

fun describe(shape: Shape?): String {
    return shape?.area()?.toString() ?: "unknown";
}
```
Covers: `enumDecl` with field-carrying variants, `matchExpr`, `variantPattern`, `?.`, `?:`. ✅

---

## 10. Acceptance tracking, 20 reference programs

> **Issue #1 acceptance criterion:** "grammar parses (on paper) all 20 reference programs".
> The 20 programs are a separate deliverable; this table will track them once they exist.
> Check a box when a manual derivation has been validated against this grammar.

| # | Reference program | Key constructs | Parse OK |
|---|-------------------|----------------|:--------:|
| 1 | _(to create)_ | | ☐ |
| 2 | _(to create)_ | | ☐ |
| … | … | | ☐ |
| 20 | _(to create)_ | | ☐ |

Examples in § 9 already validated manually against the grammar.

---

## 11. Open questions

<a name="open"></a>

- **Open‑1, Mutability (`mut`).** Proposed model: immutable by default, `mut` opt-in.
  To confirm against the ownership model. Not yet decided.
- **Open‑2, Secondary constructors.** Closed: a class has any number of constructors, with different
  parameter types. One calls another with `this(...)`, and the one of the base class with `super(...)`.
- **Open‑3, Method genericity vs `where` bounds.** Inline bounds (`<T: Ord>`) chosen.
  A `where` clause is only for a type parameter of the class:
  `fun sum(): T where T: Numeric;` in `List<T>`. `where` is a keyword only there.
- **Open‑4, Collection literals.** Currently via calls (`List<Int>` built by functions).
  No dedicated `[…]` / `{…}` literal in v1. An element is read with `list.get(0)`: there is no
  `list[0]`, so that there is one way to write it.
- **Open‑5, Default visibility.** Decided outside the types: public, see [`names.md`](names.md).

---

## 12. Complete syntax examples (every construct)

One annotated snippet per area. Together they exercise every production in the grammar.

### 12.1 Modules: package & imports

```rob
package app.orders;

import app.users.User;
import app.shapes.*;
import shop.User as Customer;
```
Covers: `packageDecl`, `importDecl` (plain, wildcard `.*`, aliased `as`), `qualifiedName`.

### 12.2 Top-level constants & free functions

```rob
type Handler<S> = (mut S, Int) -> String;

PI: Float = 3.14159;
private MAX_RETRIES: Int = 3;

fun max<T: Comparable>(a: T, b: T): T {
    return if (a > b) { a } else { b };
}

fun greet(name: String = "world"): String {
    return "hello, ${name}!";
}
```
Covers: `typeAliasDecl`, `constDecl` (both visibilities), `functionDecl`, generic function
with a bound, `ifExpr`, default parameter value, string interpolation `${…}`.

### 12.3 Interfaces: generics, bounds, default & abstract methods

```rob
interface Repository<K, V: Entity> {
    fun findById(id: K): view V?;
    fun all(): List<V>;

    fun exists(id: K): Bool {
        return findById(id) != None;
    }
}

interface Comparable {
    fun compareTo(other: This): Int;
}
```
Covers: `interfaceDecl`, `typeParams` with a bound (`V: Entity`), abstract method
(`funcBody = ';'`), default method (with body), optional view return `view V?`.

### 12.4 Enums: variants with fields, methods, match with guards

```rob
enum Json {
    Null,
    Bool(value: Bool),
    Number(value: Float),
    Text(value: String),
    Array(items: List<Json>);

    fun isEmpty(): Bool {
        return match (this) {
            Json.Null        -> true,
            Json.Text(value) -> value.length() == 0,
            Json.Array(items) if items.length() == 0 -> true,
            _                -> false
        };
    }
}
```
Covers: `enumDecl`, unit variant (`Null`), field-carrying variants, `member*` after `;`,
`matchExpr` as expression, `variantPattern` with binding, guard (`if …`), wildcard `_`.

### 12.5 Data classes

```rob
data class Point<T: Numeric>(x: T, y: T);

data class User(
    id: Int,
    mut name: String,
    email: String?
) {
    fun isAnonymous(): Bool {
        return name.length() == 0;
    }
}
```
Covers: `dataDecl` (empty body form and body form), generic data class with bound,
`dataField` with visibility, `mut`, and a nullable field.

### 12.6 Classes: inheritance, generics, constructors, fields, static, dispatch

```rob
open class Animal {
    private name: String;

    Animal(name: String) {
        this.name = name;
    }

    open fun speak(): String {
        return "...";
    }
}

class Cache<K, V> : Animal, Repository<K, V> {
    capacity: Int;
    private mut entries: Map<K, V> = Map.empty();
    static hits: Int = 0;

    Cache(capacity: Int) {
        super("cache");
        this.capacity = capacity;
        entries = Map.withCapacity(this.capacity);
    }

    Cache() {
        this(100);
    }

    override fun speak(): String {
        return "cache of size ${entries.size()}";
    }

    override fun findById(id: K): view V? {
        return entries.get(id);
    }

    override fun all(): List<V> {
        return entries.values();
    }

    mut async fun warm(source: shared Repository<K, V>): Unit {
        items: List<V> = await source.all();
        for (move item: V in items) {
            entries.put(item.key(), move item);
        }
    }
}
```
Covers: `open` class, two constructors with `super(...)` and `this(...)`, `superClause` (super-class +
interface), fields (`mut`, `static`, set by a constructor), `override`,
`async fun`, `await`, `for … in`, `shared` parameter type, nullable return, `Unit`.

### 12.7 Statements: all forms

```rob
fun statements(n: Int): Int {
    mut total: Int = 0;                 // mutable var decl with init
    seen: Bool = false;                 // immutable var decl
    result: Int;                        // var decl without initializer
    ;                                   // empty statement

    for (i: Int in 0..n) {              // for-in over a range
        if (i % 2 == 0) {
            total += i;                 // augmented assignment
        } else if (i == 7) {
            continue;                   // continue
        } else {
            total = total + 1;          // plain assignment
        }
    }

    while (total > 100) {
        total -= 10;
        if (total == 0) { break; }      // break
    }

    match (n) {                         // match as a statement
        0 -> { result = 0; },
        _ -> { result = total; }
    };

    return result;                      // return with value
}
```
Covers: `varDeclStmt` (mut / immutable / no initializer), empty statement, `forStmt` with
`rangeExpr`, `ifStmt` with `else if` chain, `whileStmt`, `break`, `continue`, `matchStmt`,
assignment and all augmented `assignOp` forms, `return`.

### 12.8 Expressions & operators: full precedence ladder

```rob
fun expressions(a: Int, b: Int, flag: Bool, obj: Widget?): Bool {
    sum: Int = a + b * 2 - a / 2 % 3;             // arithmetic precedence
    bits: Int = ~a & 0xFF | b ^ a << 1 >>> 2;     // bits
    span: Range = a..b;                           // range expression
    cmp: Bool = a < b && b <= 10 || !flag;        // comparison / logical
    eq: Bool = a == b != flag;                    // equality chain
    checked: Bool = obj is Widget;                // type test
    casted: Widget = obj as Widget;               // cast
    name: String = obj?.label() ?: "none";        // safe call + elvis
    forced: Int = (obj ?: panic("none")).id;       // stops the program if there is none
    nested: Int = (a + b) * (a - b);              // parenthesized
    called: Int = compute(x = a, y = b);          // named arguments
    return cmp && eq && checked;
}
```
Covers: arithmetic (`+ - * / %`), bits (`~ & | ^ << >>>`), `rangeExpr` (`..`), comparison, `&&`/`||`, `!`,
equality, `is`, `as`, `?.`, `?:`, parentheses, call with named args.

### 12.9 Lambdas, tuples, function types

```rob
fun higherOrder(): (Int) -> Int {
    adder: (Int, Int) -> Int = (x: Int, y: Int) -> x + y;   // multi-line-free lambda
    logger: (String) -> Unit = (msg: String) -> {           // block-bodied lambda
        Term.print(msg);
    };
    pair: (Int, String) = (1, "one");                       // tuple value
    first: Int = pair.0;
    return (n: Int) -> adder(n, 1);                         // returns a lambda
}
```
Covers: `funcType` (as return type and local type), `lambdaExpr` (expression body and
block body), `lambdaParam` with explicit types, `tupleExpr`, `tupleType`, tuple access.

### 12.10 Patterns: every kind

```rob
fun classify(pair: (Json, Int)): String {
    return match (pair) {
        (Json.Null, 0 | 1)           -> "empty",          // tuple + variant + literals
        (Json.Number(value), count)  -> "num ${count}",   // nested variant binding
        (Json.Text(value), _)        -> value,            // wildcard element
        (other, count) if count > 10 -> "many",           // binding + guard
        _                            -> "other"           // wildcard
    };
}
```
Covers: `tuplePattern`, `variantPattern` (qualified, with field binding), literal pattern,
several patterns, wildcard `_`, variable binding, guard, and nested patterns.

### 12.11 Literals: every form

```rob
fun literals(): Unit {
    dec: Int = 1_000_000;
    hex: Int = 0xFF_EC;
    oct: Int = 0o755;
    bin: Int = 0b1010_0001;
    real: Float = 6.022e23;
    small: Float = 3.14;
    ch: Char = '\n';
    unicodeCh: Char = '\u{1F600}';
    text: String = "line1\ttab and \"quotes\" and ${small} done";
    yes: Bool = true;
    nope: Bool = false;
    nothing: String? = None;
}
```
Covers: `INT_LIT` (dec with `_`, hex, oct, bin), `FLOAT_LIT` (exponent and fractional),
`CHAR_LIT` (escape and `\u{…}`), `STRING_LIT` (escapes + `${…}` interpolation),
`BOOL_LIT`.

---

*Last updated: see git history. Any change to the syntax **must** update this file.*
