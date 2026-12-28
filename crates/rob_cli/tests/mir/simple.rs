//! Programs that the compiler in Rob translates to the end.

pub const PROGRAMS: &[&str] = &[
    // numbers
    r#"
fun all(a: Int, b: Int): Int { return (a + b) * (a - b) / b % 7; }
fun bits(a: Long, b: Int): Long { return a << b >> 3 >>> b & 255 | 16 ^ a; }
fun small(a: Byte, b: Short): Bool { return a + 1 < 5 && b * b >= 9 || -a <= 3 && b - 1 > 0; }
fun reals(a: Double, b: Float): Bool {
    return (a + 1.5) * 2.0 / a - a % 3.0 > 1e300 && b * 0.1 <= 7.25 || -a >= -2.0 && b < 1.0;
}
fun wide(a: Byte, b: Short, c: Int, d: Long, e: Float): Double {
    return a.toShort().toInt().toLong().toDouble() + b.toByte().toFloat().toDouble()
        + c.toFloat().toInt().toDouble() + d.toByte().toLong().toDouble() + e.toLong().toDouble();
}
fun same(a: Double, b: Double, c: Char): Bool { return a == b || a != 0.5 || c == 'é' || c < 'z'; }
fun not(a: Int, b: Bool): Int { return if (!b) { ~a } else { -a }; }
fun shifts(): Long { return (1 << 40) + (-16 >> 2) + (-16 >>> 60); }
fun least(): Int { return -2147483648; }
fun mixed(a: Int, b: Long, c: Double): Bool { return 1 < a && 2 > b && 3.0 == c && 'a' != 'b' && true == false; }
fun main(): Int {
    println("${all(7, 3)} ${bits(1234, 5)} ${small(1, 2)} ${reals(1.0, 2.0)} ${same(1.0, 2.0, 'a')}");
    println("${wide(1, 2, 3, 4, 5.0)} ${not(3, true)} ${shifts()} ${least()} ${mixed(1, 2, 3.0)}");
    return 3;
}
"#,
    // methods of the numbers
    r#"
fun byte(a: Byte, b: Byte): Byte {
    return a.abs().min(b).max(3).addWrapping(b).subWrapping(1).mulWrapping(a)
        .addSaturating(b).subSaturating(2).mulSaturating(a);
}
fun int(a: Int, b: Int): Int {
    return a.abs().min(b).max(3).addWrapping(b).subWrapping(1).mulWrapping(a)
        .addSaturating(b).subSaturating(2).mulSaturating(a);
}
fun long(a: Long): Long? { return a.addChecked(1)?.subChecked(a)?.mulChecked(3); }
fun short(a: Short): Short? { return a.mulChecked(a); }
fun double(a: Double, b: Double): Double {
    return a.abs().min(b).max(1.0).floor() + b.ceil() + a.round() + a.sqrt() + a.exp() + a.log()
        + a.sin() + a.cos() + a.tan() + a.pow(b);
}
fun float(a: Float, b: Float): Float {
    return a.abs().min(b).max(1.0).floor() + b.ceil() + a.round() + a.sqrt() + a.tan() + a.pow(b);
}
fun tests(a: Double, b: Float): Bool { return a.isNaN() || a.isInfinite() || b.isNaN() || b.isInfinite(); }
fun order(a: Int, b: Double, c: Char, d: String): Int {
    return a.compareTo(3) + b.compareTo(0.5) + c.compareTo('a') + d.compareTo("x") + 5.compareTo(a);
}
fun hashes(a: Int, b: Bool, c: Char, d: String, e: (Int, Int?)): Long {
    return a.hash() ^ b.hash() ^ c.hash() ^ d.hash() ^ e.0.hash();
}
fun texts(a: Int, b: Double, c: Float): String { return a.toString() + b.format(2) + c.format(a) + 3.toString(); }
fun main(): Unit {
    println("${byte(1, 2)} ${int(1, 2)} ${long(5)} ${short(4)} ${double(1.0, 2.0)} ${float(1.0, 2.0)}");
    println("${tests(1.0, 2.0)} ${order(1, 2.0, 'c', "d")} ${hashes(1, true, 'c', "d", (1, None))}");
    println("${texts(1, 2.0, 3.0)} ${2.5.toInt()} ${3 == 4}");
}
"#,
    // characters and texts
    r#"
fun chars(c: Char): Bool { return c.isDigit() || c.isLetter() || c.isWhitespace(); }
fun other(c: Char, n: Int): Int { return c.toLowerCase().toInt() + c.toUpperCase().toInt() + n.toChar().toInt(); }
fun parts(text: String): String {
    return text.trim() + text.trimStart() + text.trimEnd() + text.toLowerCase() + text.toUpperCase()
        + text.substring(1, 2) + text.replace("a", "é") + text.repeat(3) + text.padStart(5)
        + text.padEnd(6, '.') + text.padStart(7, '0');
}
fun tests(text: String): Bool {
    return text.isEmpty() || text.length() > 3 || text.contains("b") || text.startsWith("c")
        || text.endsWith(text) || text.isNumeric() || text == "d" || text != "e" || text < "f";
}
fun numbers(text: String): Int { return text.toInt() + (text.toIntOrNone() ?: 0) + (text.indexOf("z") ?: 1); }
fun larger(text: String): (Long?, Double?) { return (text.toLongOrNone(), text.toDoubleOrNone()); }
fun long(text: String, c: Char, d: Double, f: Float, b: Bool, u: Unit): String {
    return "\"\\ é€😀\0\n${text}${c}${d}${f}${b}${u}${1}${"in"}${(1, text)}${'x'}%s";
}
fun grow(move text: String): String {
    mut all: String = text;
    all += "b";
    all = "${all}c";
    all += "d";
    return "${all}!";
}
fun main(): Unit {
    println("${chars('a')} ${other('a', 98)} ${parts(" a ")} ${tests("x")} ${numbers("12")}");
    println("${larger("12")} ${long("a", 'b', 1.0, 2.0, true, ())} ${grow("a")}");
    printError("end");
    print("");
    line: String? = readLine();
    assert(line == None);
    assert(1 < 2, "wrong ${1}");
    home: String? = System.env("HOME");
    println(home ?: "nowhere");
}
"#,
    // optional values, tuples and references
    r#"
fun pick(a: String?, b: Int?): String { return "${a ?: "none"} ${b ?: 3} ${a} ${b}"; }
fun nested(a: Int??, b: (Int, String?)?): Bool { return a == None || b != None && b.0 == 1; }
fun same(a: (Int, String), b: (Int, String), c: String?, d: String?): Bool { return a == b && c == d; }
fun make(n: Int): (String, (Int, Double)?)? {
    if (n == 0) { return None; }
    if (n == 1) { return Some(("one", None)); }
    return Some(("more", Some((n, 2.5))));
}
fun first(a: String, b: String): view(a) String { return a; }
fun maybe(a: String?): view String? { return a; }
fun size(a: String?): Int { return a?.length() ?: 0; }
fun change(mut a: (Int, String), mut b: Int?, mut c: String): Unit {
    a.0 += 1;
    a.1 = "new";
    b = None;
    b = Some(4);
    c += "!";
}
fun copy(a: (Int, String), b: String?): (String, String?) { return (a.1.clone(), b?.clone()); }
fun main(): Unit {
    mut pair: (Int, String) = (1, "a");
    mut number: Int? = Some(2);
    mut text: String = "b";
    change(mut pair, mut number, mut text);
    println("${pair} ${number} ${text} ${make(1)} ${make(0)} ${pick(Some("a"), None)}");
    println("${nested(Some(None), Some((1, None)))} ${same(pair, (2, "c"), None, Some("d"))}");
    println("${first(text, "other")} ${maybe(Some("x"))} ${size(None)} ${copy(pair, Some("z"))}");
    unit: Unit = ();
    println("${unit} ${unit == ()}");
}
"#,
    // loops, and the end of the values
    r#"
LIMIT: Int = 5;
NAME: String = "rob ${LIMIT}";
PAIR: (Int, String?) = (1, Some("x"));
fun sum(n: Int): Int {
    mut all: Int = 0;
    for (i: Int in 0..n) {
        if (i == 3) { continue; }
        if (i > LIMIT) { break; }
        all += i;
    }
    while (all > 10) {
        if (all % 2 == 0) { all -= 1; continue; }
        all -= 3;
    }
    return all;
}
fun loops(n: Int): Int {
    mut count: Int = 0;
    for (a: Int in 0..n) { for (b: Int in a..n) { if (b % a.max(1) == 0) { count += 1; } } }
    loop: Range = 1..4;
    for (c: Int in loop) { count += c; }
    return count;
}
fun take(move text: String): Int { return text.length(); }
fun sometimes(test: Bool): Int {
    text: String = "a${test}";
    pair: (String, String) = ("b${test}", "c");
    if (test) { return take(move text) + take(move pair.0); }
    return 1;
}
fun inLoop(n: Int): String {
    mut last: String = "";
    for (i: Int in 0..n) {
        text: String = "${i}";
        if (i == 2) { last = text; }
    }
    return last;
}
fun power(n: Int, by: Int): Int { return if (by == 0) { 1 } else { n * power(n, by - 1) }; }
fun kind(n: Int): String {
    return match (n) { 0 -> "zero", 1 | 2 -> "few", 3..=9 -> "some", _ if n < 0 -> "less", _ -> "many" };
}
fun word(text: String): Int { return match (text) { "a" -> 1, "b" -> 2, _ -> 3 }; }
fun wrong(n: Int): Int { if (n > 1) { panic("too ${n}"); } return n; }
fun identity<T>(move value: T): T { return value; }
fun main(): Unit {
    println("${sum(9)} ${loops(4)} ${sometimes(true)} ${inLoop(4)} ${power(2, 5)} ${kind(4)}");
    println("${word("b")} ${wrong(1)} ${NAME} ${PAIR.0} ${identity("x")} ${identity(4)}");
    Log.info("done");
    Log.debug("detail ${LIMIT}");
}
"#,
    // what is rarely written
    r#"
fun few(): Byte { return 1 + 2 | 4 & 3 ^ 1; }
fun edges(): String { return " ~\u{7f}\u{80}\u{7ff}\u{800}\u{ffff}\u{10000}"; }
fun wholes(): (Double, Float, Double) { return (3, -4, 9223372036854775808); }
fun large(): Double { return -1e300 + 1e-300 + 0.1 + 123456789012345680.0; }
fun copyOf<T: Clonable>(a: T): T { return a.clone(); }
fun hashOf<T: Hashable>(a: T): Long { return a.hash(); }
fun shown(n: Int): String { return "${(n, "x")}"; }
fun both(n: Int): Int {
    pair: ((String, String), String) = (("a${n}", "b"), "c");
    if (n == 1) { return first(move pair); }
    if (n == 2) { return second(move pair.0); }
    if (n == 3) { return pair.0.1.length() + third(move pair.0.0); }
    return 0;
}
fun either(n: Int): Int {
    pair: ((String, String), String) = (("a${n}", "b"), "c");
    mut size: Int = 0;
    if (n == 1) { size = first(move pair); } else if (n == 2) { size = second(move pair.0); }
    return size;
}
fun view_<T>(a: T): view T { return a; }
fun wrapped<T>(a: T): view T? { return Some(a); }
fun lent(mut a: String?): Int { b: view String? = view_(a); return (b?.length() ?: 0) + (a?.length() ?: 0) + length(a); }
fun length(a: String?): Int { return a?.length() ?: 0; }
fun within(a: String?): Bool { b: view String?? = wrapped(a); return b == None; }
fun first(move a: ((String, String), String)): Int { return a.1.length(); }
fun second(move a: (String, String)): Int { return a.1.length(); }
fun third(move a: String): Int { return a.length(); }
fun never(n: Int): Int {
    x: Int = if (n > 0) { n } else { panic("less") };
    return x;
}
fun again(a: String??): view String?? { return a; }
fun deep(a: String??): Bool { b: view String?? = again(a); return b == None; }
fun up(mut a: Int): Unit { more(mut a); a += 1; }
fun more(mut a: Int): Unit { a *= 2; }
fun look(a: (String, Int)): view String { b: view (String, Int) = a; c: view String = b.0; return c; }
fun maybe(a: (String, Int?)): view String? { return Some(a.0); }
fun loop(a: Int): Int {
    mut b: Int = a;
    while (b > 0) { b -= 1; if (b == 7) { continue; } if (b == 5) { continue; } b -= 1; }
    return b;
}
fun fill(a: String, c: Char): String { return a.repeat(0) + a.padEnd(3, c) + 1.5.format(0); }
fun main(): Unit {
    mut n: Int = 1;
    up(mut n);
    println("${few()} ${edges()} ${wholes()} ${large()} ${shown(2)} ${both(n)} ${never(1)} ${loop(n)}");
    println("${copyOf(("a", 1))} ${copyOf(Some("b"))} ${hashOf(("a", 1))} ${hashOf(Some('c'))} ${deep(Some(None))} ${look(("a", 1))} ${maybe(("b", None))}");
    mut text: String? = Some("text");
    println("${fill("a", 'b')} ${either(2)} ${lent(mut text)} ${within(None)}");
}
"#,
    // ranges, and values behind a `mut view`
    r#"
fun behind(mut n: Int, mut yes: Bool): String {
    kind: String = match (n) { 1 if yes -> "one", _ -> "other" };
    while (!yes) { yes = true; }
    return "${-n} ${~n} ${!yes} ${1 << n} ${n << 2} ${n + 1 == n} ${kind}";
}
fun up(mut n: Int): Range { return n..n + 2; }
fun main(): Unit {
    mut n: Int = 1;
    mut yes: Bool = false;
    r: Range = up(mut n);
    println("${behind(mut n, mut yes)} ${r} ${r == 1..3} ${r != 0..3} ${r.toString()} ${Some(r) == None}");
}
"#,
    // classes
    r#"
class Point(mut x: Int, mut isBig: Bool) {
    mut name: String = "p";
    mut far: (Int, String)? = None;
    fun sum(): Int { return x + name.length(); }
    mut fun move_(by: Int): Unit { x += by; isBig = x > 3; name += "!"; far = Some((x, name.clone())); }
}
data class Pair(left: String, right: Int?) : Clonable;
data class Small(a: Byte, b: Long, c: Bool) : Copy;
data class Outer(pair: Pair, small: Small, mut other: Pair?) : Clonable;
class Empty;
class Alike(id: Int, text: String) : Equatable, Hashable {
    override fun equals(other: Alike): Bool { return id == other.id; }
    override fun hash(): Long { return id.hash(); }
    override fun toString(): String { return "n${id}"; }
}
data class Two(a: Alike, b: Alike) : Hashable;
class Copied(n: Int, text: String) : Clonable {
    override fun clone(): Copied { return Copied(n + 1, text.clone()); }
}
data class Many(one: Copied, n: Int) : Clonable;
class Closed(name: String) : Droppable { override mut fun drop(): Unit { println("end ${name}"); } }
class Around(one: Closed, two: Closed?);
fun taken(move o: Outer): String { p: Pair = o.pair; return p.left.clone(); }
fun some(o: Outer): view Pair? { return o.other; }
fun maybe(isTaken: Bool): Unit {
    a: Around = Around(Closed("a"), Some(Closed("b")));
    if (isTaken) { c: Closed = a.one; println(c.name); }
}
fun main(): Unit {
    mut p: Point = Point(1, false);
    p.move_(4);
    println("${p.sum()} ${p.isBig} ${p.name} ${p.far}");
    mut o: Outer = Outer(Pair("a", Some(3)), Small(1, 2, true), None);
    c: Outer = o.clone();
    println("${o == c} ${o} ${c.small.b} ${some(o) == None}");
    o.other = Some(Pair("z", None));
    println("${o == c} ${o != c} ${o.small == c.small} ${o.small} ${some(o)}");
    println(taken(move o));
    a: Alike = Alike(1, "x");
    b: Alike = Alike(1, "y");
    println("${a == b} ${a} ${a.hash() == b.hash()} ${Two(move a, move b).hash() != 0}");
    m: Many = Many(Copied(1, "t"), 2);
    println("${m.clone().one.n} ${Empty()}");
    maybe(true);
    maybe(false);
}
"#,
    // enums
    r#"
enum Shape : Clonable, Hashable {
    Circle(radius: Double2),
    Named(name: String, other: (Int, String?)),
    Flag(on: Bool, small: Byte),
    Nothing_;
    fun size(): Int {
        return match (this) {
            Shape.Circle(r) -> r.n,
            Shape.Named(name, _) -> name.length(),
            Shape.Flag(on, small) if on -> small.toInt(),
            Shape.Flag(_, _) | Shape.Nothing_ -> 0
        };
    }
}
data class Double2(n: Int) : Copy, Hashable;
enum Side : Copy, Equatable { Left, Right }
enum Tree : Clonable, Equatable {
    Leaf,
    Node(left: Tree, value: Int, right: Tree?)
}
fun depth(t: Tree): Int {
    return match (t) {
        Tree.Leaf -> 0,
        Tree.Node(left, _, right) -> 1 + depth(left).max(match (right) { Some(r) -> depth(r), None -> 0 })
    };
}
fun nameOf(move s: Shape): String { return match (move s) { Shape.Named(name, _) -> name, _ -> "none" }; }
fun turn(mut s: Side): Unit { s = if (s == Side.Left) { Side.Right } else { Side.Left }; }
fun main(): Unit {
    a: Shape = Shape.Named("abc", (1, Some("d")));
    mut b: Shape = a.clone();
    println("${a} ${a == b} ${a.hash() == b.hash()} ${b.size()} ${Shape.Nothing_}");
    b = Shape.Flag(true, 7);
    println("${a == b} ${b} ${b.size()} ${nameOf(move a)} ${Shape.Circle(Double2(2)).size()}");
    t: Tree = Tree.Node(Tree.Node(Tree.Leaf, 1, None), 2, Some(Tree.Leaf));
    u: Tree = t.clone();
    println("${depth(t)} ${t == u} ${t} ${t == Tree.Leaf}");
    mut s: Side = Side.Left;
    turn(mut s);
    println("${s}");
}
"#,
    // a class that contains itself
    r#"
class Node(mut value: Int, mut next: Node?, mut pair: (Int, Node)?);
data class Link(value: String, next: Link?) : Clonable, Hashable;
class First(mut second: Second?);
class Second(mut first: First?, n: Int);
fun length(n: Node?): Int { return match (n) { Some(node) -> 1 + length(node.next), None -> 0 }; }
fun put(mut n: Node, value: Int): Unit {
    n.next = Some(Node(value, None, None));
    n.pair = Some((value, Node(1, None, None)));
    n.next = None;
}
fun change(mut n: Node): Unit {
    if (n.next != None) { n.next.value += 1; }
}
fun rest(move n: Node): Node? { next: Node? = n.next; return next; }
fun pairOf(n: Node): Int { return match (n.pair) { Some((a, b)) -> a + b.value, None -> 0 }; }
fun main(): Unit {
    mut n: Node = Node(1, Some(Node(2, None, None)), None);
    change(mut n);
    println("${n.next?.value} ${length(n.next)}");
    put(mut n, 5);
    println("${n.next?.value} ${pairOf(n)}");
    println("${rest(move n) == None}");
    l: Link = Link("a", Some(Link("b", None)));
    m: Link = l.clone();
    println("${l} ${l == m} ${l.hash() == m.hash()} ${l.next?.next == None}");
    mut f: First = First(None);
    f.second = Some(Second(None, 3));
    println("${f.second?.n} ${f.second?.first == None}");
}
"#,
    // errors
    r#"
enum Problem : Error {
    Small(n: Int),
    Named(name: String);
    override fun message(): String { return "problem"; }
}
class Other(text: String) : Error { override fun message(): String { return text.clone(); } }
fun small(n: Int): Int throws Problem {
    if (n < 0) { throw Problem.Small(n); }
    if (n > 9) { throw Problem.Named("large ${n}"); }
    return n * 2;
}
fun nothing(n: Int): Unit throws Other { if (n == 0) { throw Other("zero"); } }
fun text(n: Int): String throws Problem {
    kept: String = "kept";
    return "${kept} ${try small(n)} ${try small(n + 1)}";
}
fun optional(n: Int): (String?, Bool) throws Other { try nothing(n); return (Some("a"), true); }
fun shown(n: Int): String {
    try { return try text(n); } catch (e: Problem) {
        return match (e) { Problem.Small(m) -> "small ${m}", Problem.Named(name) -> name.clone() };
    }
}
fun main(): Unit {
    println("${shown(1)} ${shown(-1)} ${shown(9)}");
    try { println("${try optional(1)}"); println("${try optional(0)}"); }
    catch (e: Other) { println(e.text); }
}
"#,
    // written texts, levels of `Log`, parts taken out of boxes
    r#"
data class Own(n: Int) { override fun toString(): String { return "own ${n}"; } }
data class Two(a: Own, b: Own?);
enum Tree { Node(left: Tree, value: Int, right: Tree), Leaf(name: String); }
fun leftOf(move t: Tree): Tree {
    return match (move t) { Tree.Node(left, _, _) -> left, Tree.Leaf(name) -> Tree.Leaf(name + "!") };
}
fun nameOf(t: Tree): String {
    return match (t) { Tree.Node(_, value, _) -> "node ${value}", Tree.Leaf(name) -> name.clone() };
}
class Chain(mut value: Int, mut next: Chain?);
data class Out(inside: In, n: Int);
data class In(back: Out?);
fun fill(mut c: Chain?): Unit { c = Some(Chain(7, None)); }
fun main(): Unit {
    println("${Two(Own(1), Some(Own(2)))} ${Two(Own(3), None)}");
    t: Tree = Tree.Node(Tree.Leaf("a"), 1, Tree.Leaf("b"));
    println(nameOf(t));
    l: Tree = leftOf(move t);
    println(nameOf(l));
    println(nameOf(leftOf(move l)));
    mut c: Chain = Chain(1, None);
    fill(mut c.next);
    println("${c.next?.value}");
    println("${Out(In(Some(Out(In(None), 1))), 2)}");
    trace: LogLevel = LogLevel("TRACE", 5);
    Log.at(trace, "never shown");
    Log.at(LogLevel("AUDIT", 45), "shown");
}
"#,
];
