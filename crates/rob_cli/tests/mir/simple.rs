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
class Point {
    mut x: Int;
    mut isBig: Bool;
    mut name: String = "p";
    mut far: (Int, String)? = None;

    Point(x: Int, isBig: Bool) {
        this.x = x;
        this.isBig = isBig;
    }

    fun sum(): Int { return x + name.length(); }
    mut fun move_(by: Int): Unit { x += by; isBig = x > 3; name += "!"; far = Some((x, name.clone())); }
}
data class Pair(left: String, right: Int?) : Clonable;
data class Small(a: Byte, b: Long, c: Bool) : Copy;
data class Outer(pair: Pair, small: Small, mut other: Pair?) : Clonable;
class Empty;
class Alike : Equatable, Hashable {
    id: Int;
    text: String;

    Alike(id: Int, text: String) {
        this.id = id;
        this.text = text;
    }

    override fun equals(other: Alike): Bool { return id == other.id; }
    override fun hash(): Long { return id.hash(); }
    override fun toString(): String { return "n${id}"; }
}
data class Two(a: Alike, b: Alike) : Hashable;
class Copied : Clonable {
    n: Int;
    text: String;

    Copied(n: Int, text: String) {
        this.n = n;
        this.text = text;
    }

    override fun clone(): Copied { return Copied(n + 1, text.clone()); }
}
data class Many(one: Copied, n: Int) : Clonable;
class Closed : Droppable { name: String; Closed(name: String) { this.name = name; } override mut fun drop(): Unit { println("end ${name}"); } }
data class Around(one: Closed, two: Closed?);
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
data class Node(mut value: Int, mut next: Node?, mut pair: (Int, Node)?);
data class Link(value: String, next: Link?) : Clonable, Hashable;
data class First(mut second: Second?);
data class Second(mut first: First?, n: Int);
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
class Other : Error { text: String; Other(text: String) { this.text = text; } override fun message(): String { return text.clone(); } }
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
data class Chain(mut value: Int, mut next: Chain?);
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
    // lists
    r#"
data class Point(x: Int, name: String) : Clonable, Equatable, Hashable;
class Version : Clonable, Comparable {
    major: Int;
    minor: Int;

    Version(major: Int, minor: Int) {
        this.major = major;
        this.minor = minor;
    }

    override fun compareTo(other: Version): Int { return major.compareTo(other.major); }
}
data class Tree(value: Int, mut children: List<Tree>);
data class Bag(l: List<Int>, m: List<Int?>, a: Array<Int, 2>) : Clonable, Equatable, Hashable;
fun sizeOf(t: Tree): Int {
    mut n: Int = 1;
    for (c: Tree in t.children) { n += sizeOf(c); }
    return n;
}
fun change(mut l: List<Int>): Unit {
    l.set(0, 7); l.swap(0, 1); l.add(4); l.insert(1, 9);
    old: Int = l.removeAt(2);
    println("${old} ${l.removeLast()} ${l}");
    l.clear();
}
fun total(l: List<Int>): Int {
    mut n: Int = 0;
    for (i: Int in 0..l.size()) { n += l.get(i); }
    return n;
}
fun view_(l: List<String>, i: Int): view String { return l.get(i); }
fun rename(mut all: List<String>): Unit {
    for (mut s: String in mut all) { s += "!"; }
    mut first: mut view String = all.getMut(0);
    first += "?";
}
fun take(move l: List<String>, stop: Int): String {
    mut n: Int = 0;
    for (move s: String in move l) { if (n == stop) { return s; } n += 1; }
    return "none";
}
fun flags(n: Int): List<Bool> { mut l: List<Bool> = List.filled(n, false); l.set(1, true); l.add(true); return l; }
fun main(): Unit {
    mut l: List<Int> = List.of(1, 2, 3);
    println("${total(l)} ${l.size()} ${l.isEmpty()} ${l.contains(2)} ${l.sum()}");
    change(mut l);
    println("${l} ${l == List.of(1)} ${Bag(l.clone(), List.of(None, Some(2)), Array.of(1, 2)).hash()}");
    mut names: List<String> = List.of("b", "a", "c");
    rename(mut names);
    println("${view_(names, 0)} ${names.join(", ")} ${names.sorted()} ${names.contains("a!")}");
    println("${names.slice(1, 3)} ${names.drop(1)} ${names.drop(9)}");
    names.addAll(List.of("x"));
    more: List<String> = names.clone().append("y").appendAll(List.of("z"));
    println("${more} ${more == names} ${take(move more, 1)}");
    println("${List.of(2.5, 1.5).sorted()} ${List.of(0.5, 1.0).sum()} ${List.of('b', 'a').sorted()}");
    println("${List.of(3, 1, 2).sorted()} ${flags(3)}");
    points: List<Point> = List.of(Point(1, "a"), Point(2, "b"));
    println("${points} ${points.contains(Point(2, "b"))} ${points.clone() == points}");
    versions: List<Version> = List.of(Version(2, 1), Version(1, 3));
    for (v: Version in versions.sorted()) { println("${v.major} ${v.minor}"); }
    deep: List<List<Int>> = List.of(List.of(1), List.empty());
    println("${deep} ${deep.get(0).get(0)} ${deep == deep.clone()}");
    mixed: List<(Int, String?)> = List.of((1, Some("a")), (2, None));
    println("${mixed} ${mixed.contains((2, None))}");
    maybe: List<Int?> = List.of(Some(1), None);
    println("${maybe.contains(None)} ${maybe}");
    t: Tree = Tree(1, List.of(Tree(2, List.empty()), Tree(3, List.of(Tree(4, List.empty())))));
    println("${sizeOf(t)}");
    println("${"a b".split(" ")} ${"ab".toChars()} ${System.arguments().size() >= 0}");
    for (c: Char in "aé") { println("${c}"); }
}
"#,
    // maps, sets and queues
    r#"
data class Key(a: Int, b: String) : Clonable, Equatable, Hashable;
fun count(words: List<String>): Map<String, Int> {
    mut all: Map<String, Int> = Map.empty();
    for (w: String in words) { all.put(w.clone(), (all.get(w) ?: 0) + 1); }
    return all;
}
fun grow_(mut m: Map<Int, List<String>>): Unit { m.getMut(1)?.add("+"); m.getMut(2)?.clear(); }
fun main(): Unit {
    mut m: Map<String, Int> = count(List.of("a", "b", "a"));
    println("${m} ${m.size()} ${m.isEmpty()} ${m.contains("b")} ${m.get("z")} ${m.get("a")}");
    println("${m.put("a", 5)} ${m.remove("b")} ${m.remove("b")} ${m.keys()} ${m.values()} ${m.entries()}");
    for (e: (String, Int) in m) { println("${e.0} ${e.1}"); }
    println("${m == m.clone()}");
    m.clear();
    mut names: Map<Int, List<String>> = Map.empty();
    names.put(1, List.of("one"));
    grow_(mut names);
    println("${names} ${names.get(1)}");
    mut keys: Map<Key, List<Int>> = Map.empty();
    keys.put(Key(1, "a"), List.of(1, 2));
    println("${keys.get(Key(1, "a"))} ${keys}");
    mut pairs: Set<(Int, String)> = Set.empty();
    println("${pairs.add((1, "a"))} ${pairs.add((1, "a"))} ${pairs.contains((1, "a"))} ${pairs}");
    println("${pairs.remove((1, "a"))} ${pairs.remove((1, "a"))} ${pairs.size()}");
    mut ids: Set<Int> = Set.empty();
    for (i: Int in 0..5) { ids.add(i % 3); }
    println("${ids} ${ids.clone() == ids}");
    mut q: Queue<String> = Queue.empty();
    q.addLast("b"); q.addFirst("a"); q.addLast("c");
    println("${q} ${q.first()} ${q.last()} ${q.size()} ${q.isEmpty()} ${q == q.clone()}");
    println("${q.removeFirst()} ${q.removeLast()} ${q}");
    for (s: String in q) { println(s); }
    q.clear();
    println("${q.removeFirst()}");
    mut n: Queue<Int> = Queue.empty();
    n.addLast(1);
    println("${n.removeLast()}");
}
"#,
    // arrays
    r#"
data class Grid(mut cells: Array<Int, 4>, mut big: Array<Long, 100>);
fun sum(a: Array<Int, 4>): Int { mut n: Int = 0; for (x: Int in a) { n += x; } return n; }
fun sumBig(a: Array<Long, 100>): Long { mut n: Long = 0; for (i: Int in 0..a.size()) { n += a.get(i); } return n; }
fun change(mut a: Array<Long, 100>): Unit { for (i: Int in 0..100) { a.set(i, i.toLong()); } }
fun main(): Unit {
    mut a: Array<Int, 4> = Array.of(4, 2, 3, 1);
    a.set(0, 9); a.swap(1, 2);
    println("${a} ${sum(a)} ${a.size()} ${a.contains(3)} ${a == a.clone()}");
    mut big: Array<Long, 100> = Array.filled(1);
    change(mut big);
    println("${sumBig(big)} ${big.get(5)} ${big.clone() == big} ${big.sum()}");
    mut texts: Array<String, 2> = Array.filled("a");
    texts.set(1, "b");
    for (s: String in texts) { println(s); }
    for (move s: String in move texts) { println(s); }
    names: Array<String, 20> = Array.filled("x");
    println(names.join(""));
    mut g: Grid = Grid(Array.filled(0), move big);
    g.cells.set(2, 5); g.big.set(3, 7);
    println("${g.cells} ${g.big.get(3)} ${g.cells.toList()}");
}
"#,
    // views of lists, and an array of the same class
    r#"
class Missing : Error { override fun message(): String { return "missing"; } }
data class Fork(value: Int, mut next: Array<Fork?, 2>);
fun row(l: List<List<Int>>, i: Int): view List<Int> throws Missing {
    if (i >= l.size()) { throw Missing(); }
    return l.get(i);
}
fun read(l: List<List<Int>>): Int throws Missing {
    first: view List<Int> = try row(l, 0);
    mut n: Int = 0;
    for (i: Int in 0..first.size()) { n += first.get(i); }
    for (one: List<Int> in l) { n += one.get(0) + one.size(); }
    return n;
}
fun follow(mut l: List<Int>): Int {
    mut a: mut view List<Int> = l;
    mut b: mut view List<Int> = a;
    b.add(1);
    return a.size() + a.get(0);
}
fun main(): Unit {
    try { println("${try read(List.of(List.of(1, 2), List.of(3)))}"); } catch (e: Missing) { println(e.message()); }
    mut l: List<Int> = List.of(5);
    println("${follow(mut l)} ${l.size()}");
    mut f: Fork = Fork(1, Array.of(None, Some(Fork(2, Array.of(None, None)))));
    f.next.set(0, Some(Fork(3, Array.of(None, None))));
    println("${f.next.get(0)?.value} ${f.next.get(1)?.value} ${f.next.size()}");
}
"#,
    // lambdas: what they keep, where they go, and their errors
    r#"
class Missing : Error { name: String; Missing(name: String) { this.name = name; } override fun message(): String { return "no ${name}"; } }
data class Button(label: String, onClick: (String) -> Int);
data class Late(mut run: (() -> String)?);
data class Point(x: Int, y: Int) : Clonable;
fun twice(f: (Int) -> Int): Int { return f(f(1)); }
fun adder(n: Int): (Int) -> Int { return move (x: Int) -> x + n; }
fun greeter(move name: String): (String) -> String { return move (end: String) -> "${name}${end}"; }
fun attempt(f: (String) -> Int throws Missing): Int throws Missing { return try f("a") + try f("bc"); }
fun half(n: Int): Int { return n / 2; }
fun main(): Unit {
    println("${twice((x: Int) -> x * 3)} ${twice((x: Int) -> half(x))}");
    step: Int = 5;
    mut total: Int = 0;
    add: (Int) -> Int = (x: Int) -> x + step;
    println("${twice(add)} ${add(2)} ${adder(10)(1)}");
    mut count: (Int) -> Unit = (n: Int) -> { total += n; };
    count(2);
    count(3);
    println("${total}");
    greet: (String) -> String = greeter("Bob");
    println("${greet("!")}${greet("?")}");
    point: Point = Point(1, 2);
    names: List<String> = List.of("a", "b");
    show: () -> String = move () -> "${point.x} ${names.join("+")}";
    println(show());
    try { println("${try attempt((s: String) -> s.length())}"); } catch (e: Missing) { println(e.message()); }
    try {
        println("${try attempt((s: String) -> { if (s == "bc") { throw Missing(s.clone()); } return 1; })}");
    } catch (e: Missing) {
        println(e.message());
    }
    b: Button = Button("ok", move (s: String) -> s.length() + step);
    println("${b.label} ${b.onClick("abc")}");
    mut all: List<(Int) -> Int> = List.of((x: Int) -> x + 1, adder(3));
    all.add((x: Int) -> half(x));
    for (f: (Int) -> Int in all) { println("${f(10)}"); }
    mut late: Late = Late(None);
    println("${late.run == None}");
    println("${add} ${Some(b)}");
    text: String = "later";
    late.run = Some(move () -> text.clone());
    run: view (() -> String)? = late.run;
    if (run != None) { println(run()); }
}
"#,
    // the methods that receive a lambda
    r#"
data class User(name: String, age: Int) : Clonable, Hashable;
data class Bag(mut names: Map<String, List<Int>>);
fun main(): Unit {
    numbers: List<Int> = List.of(5, 2, 9, 4);
    least: Int = 3;
    println("${numbers.filter((n: Int) -> n > least)} ${numbers.map((n: Int) -> "n${n}")}");
    println("${numbers.reduce(0, (a: Int, b: Int) -> a + b)} ${numbers.sortedBy((n: Int) -> -n)}");
    println(numbers.reduce("", (a: String, b: Int) -> "${a}${b}"));
    users: List<User> = List.of(User("Zoe", 30), User("Al", 41), User("Bo", 7));
    println("${users.filter((u: User) -> u.age > 10)} ${users.map((u: User) -> u.name.clone())}");
    println("${users.sortedBy((u: User) -> u.name.clone())} ${users.sortedBy((u: User) -> u.age)}");
    println("${users.sortedBy((u: User) -> u.age.toDouble() / 2.0)}");
    println("${users.map((u: User) -> (u.name.clone(), u.age)).filter((p: (String, Int)) -> p.1 < 40)}");
    println("${users.map((u: User) -> if (u.age > 10) { Some(u.age) } else { None })}");
    small: Array<Int, 3> = Array.of(1, 2, 3);
    println("${small.map((n: Int) -> n * n)} ${small.map((n: Int) -> "${n}")}");
    large: Array<Long, 60> = Array.filled(2);
    println("${large.map((n: Long) -> n * 2).sum()}");
    println("${small.reduce(1, (a: Int, b: Int) -> a * b)}");
    mut bag: Bag = Bag(Map.empty());
    bag.names.getOrPut("a", () -> List.empty()).add(1);
    bag.names.getOrPut("a", () -> List.empty()).add(2);
    bag.names.getOrPut("b", () -> List.of(least)).add(4);
    println("${bag.names}");
    mut ages: Map<User, Int> = Map.empty();
    println("${ages.getOrPut(User("x", 1), () -> 8)} ${ages.getOrPut(User("x", 1), () -> 9)}");
    word: String? = Some("tree");
    none: String? = None;
    three: Int? = Some(3);
    println("${word.map((s: String) -> s.length())} ${none.map((s: String) -> s.length())}");
    println("${word.filter((s: String) -> s.length() > 9)} ${word.filter((s: String) -> s == "tree")}");
    println("${word.flatMap((s: String) -> s.toIntOrNone())} ${three.map((n: Int) -> n + least)}");
}
"#,
    // the open classes and the interfaces
    r#"
interface Shape : Clonable, Equatable, Hashable {
    fun area(): Double;
    mut fun grow(by: Double): Unit;
    move fun close(): String;
    fun name(): String { return "shape"; }
}
interface Named { fun label(before: String): String; }
data class Circle(mut radius: Double) : Shape, Named {
    override fun area(): Double { return radius * radius * 3.0; }
    override mut fun grow(by: Double): Unit { radius = radius + by; }
    override move fun close(): String { return "closed ${radius}"; }
    override fun label(before: String): String { return "${before}circle"; }
    override fun hash(): Long { return radius.toLong(); }
    override fun equals(other: Circle): Bool { return radius == other.radius; }
}
data class Box(mut side: Double, tag: String) : Shape {
    override fun area(): Double { return side * side; }
    override mut fun grow(by: Double): Unit { side = side * by; }
    override move fun close(): String { return tag; }
    override fun name(): String { return "box ${tag}"; }
    override fun hash(): Long { return side.toLong(); }
    override fun equals(other: Box): Bool { return side == other.side && tag == other.tag; }
}
open class Animal : Clonable {
    name: String;
    mut age: Int;

    Animal(name: String, age: Int) {
        this.name = name;
        this.age = age;
    }

    open fun sound(): String { return "..."; }
    open mut fun older(): Int { age = age + 1; return age; }
    fun both(): String { return "${name} ${this.sound()} ${age}"; }
}
class Dog : Animal {
    name: String;
    age: Int;
    friends: List<String>;

    Dog(name: String, age: Int, friends: List<String>) {
        super(name.clone(), age);
        this.name = name;
        this.age = age;
        this.friends = friends;
    }

    override fun sound(): String { return "woof ${friends.size()}"; }
}
class Cat : Animal {
    name: String;
    age: Int;

    Cat(name: String, age: Int) {
        super(name.clone(), age);
        this.name = name;
        this.age = age;
    }

    override fun sound(): String { return "meow"; }
    override mut fun older(): Int { return 9; }
}
data class Missing(code: Int) : Error { override fun message(): String { return "missing ${code}"; } }
interface Reader {
    fun read(at: Int): String throws Missing;
    fun word(): String? { return None; }
}
class Fixed : Reader {
    text: String;

    Fixed(text: String) {
        this.text = text;
    }

    override fun read(at: Int): String throws Missing {
        if (at > 3) { throw Missing(at); }
        return "${text}${at}";
    }
}
enum Level : Named {
    Low,
    High(by: Int);
    override fun label(before: String): String { return "${before}level"; }
}
fun make(kind: Int): Shape { return if (kind == 0) { Circle(2.0) } else { Box(3.0, "b") }; }
fun grown(mut shape: Shape): Double { shape.grow(1.0); return shape.area(); }
fun show(shape: Shape): String { return "${shape.name()} ${shape.area()} ${shape}"; }
fun aged(mut animal: Animal): Int { return animal.older() + animal.age; }
fun nothing(maybe: Bool): Shape? { return if (maybe) { Some(Box(1.0, "maybe")) } else { None }; }
fun read(reader: Reader, at: Int): String throws Missing { return try reader.read(at); }
fun main(): Unit {
    mut one: Shape = make(0);
    mut two: Shape = make(1);
    println("${show(one)} ${show(two)} ${one == two} ${one == Circle(2.0)} ${one.hash()} ${two.hash()}");
    println("${grown(mut one)} ${grown(mut two)}");
    one = Circle(7.0);
    mut circle: Circle = Circle(1.5);
    println("${show(one)} ${grown(mut circle)} ${show(circle)}");
    copy: Shape = one.clone();
    mut all: List<Shape> = List.of(move copy, make(1), Circle(4.0));
    for (shape: Shape in all) { println(show(shape)); }
    all.set(1, Circle(5.0));
    println("${all} ${all.clone() == all} ${all.contains(make(0))}");
    println(two.close());
    mut animals: List<Animal> = List.of(Dog("Rex", 3, List.of("a", "b")), Cat("Tom", 5), Animal("Bug", 1));
    for (mut animal: Animal in mut animals) { println("${animal.both()} ${aged(mut animal)}"); }
    dog: Animal = Dog("Max", 2, List.empty());
    println("${dog.name} ${dog.clone().both()}");
    if (dog is Dog) { println("${dog.friends.size()}"); }
    first: view Animal = animals.get(1);
    println("${first is Cat} ${first.sound()}");
    maybe: Shape? = nothing(true);
    if (maybe != None) { println(show(maybe)); }
    println("${nothing(false)} ${maybe is Box} ${nothing(true) == maybe}");
    named: List<Named> = List.of(Circle(1.0), Level.High(2), Level.Low);
    for (item: Named in named) { println(item.label("a ")); }
    reader: Reader = Fixed("t");
    println("${reader.word()}");
    try { println("${try read(reader, 1)} ${try reader.read(5)}"); } catch (e: Missing) { println(e.message()); }
    pair: (Shape, Int) = (make(0), 3);
    println("${pair.0.area()} ${pair}");
    mut ages: Map<String, Animal> = Map.empty();
    ages.put("x", Cat("Kit", 1));
    println(ages.get("x")?.both() ?: "none");
}
"#,
    // the objects that several handles share
    r#"
data class User(name: String, age: Int) : Clonable, Hashable, Comparable {
    override fun compareTo(other: User): Int { return age.compareTo(other.age); }
}
class Node {
    name: String;
    next: shared Node?;
    up: weak Node?;
    mut seen: Int = 0;

    Node(name: String, next: shared Node?, up: weak Node?) {
        this.name = name;
        this.next = next;
        this.up = up;
    }
}
open class Item { name: String; Item(name: String) { this.name = name; } open fun price(): Int { return 1; } }
class Book : Item {
    name: String;
    pages: Int;

    Book(name: String, pages: Int) {
        super(name.clone());
        this.name = name;
        this.pages = pages;
    }

    override fun price(): Int { return pages * 2; }
}
class Shop {
    items: List<shared Item>;
    best: shared Item;

    Shop(items: List<shared Item>, best: shared Item) {
        this.items = items;
        this.best = best;
    }

    fun total(): Int { return items.reduce(0, (sum: Int, item: shared Item) -> sum + item.price()); }
}
class Log : Droppable { text: String; Log(text: String) { this.text = text; } override mut fun drop(): Unit { println("end of ${text}"); } }
fun nameOf(user: User): String { return user.name.clone(); }
fun older(user: shared User): Int { return user.age + 1; }
fun priceOf(item: Item): Int { return item.price(); }
fun kept(item: shared Item): shared Item { return item; }
fun last(node: shared Node): shared Node {
    mut found: shared Node = node;
    while (true) {
        next: shared Node? = found.next;
        if (next == None) { return found; }
        found = next;
    }
}
fun main(): Unit {
    user: shared User = shared User("Ana", 30);
    other: shared User = user;
    println("${user} ${other == user} ${nameOf(user)} ${older(other)} ${user.hash() == other.hash()}");
    mut users: List<shared User> = List.of(user, shared User("Bo", 20), other);
    println("${users.sorted()} ${users.contains(user)} ${users.clone().size()}");
    mut watch: weak User = weak(user);
    println("${watch.get()?.name?.clone() ?: "gone"}");
    if (users.size() > 2) {
        short: shared User = shared User("Cy", 1);
        watch = weak(short);
        println("${watch.get()}");
    }
    println("${watch.get() == None}");
    again: weak User = watch;
    println("${again.get() == None}");
    end: shared Node = shared Node("end", None, None);
    start: shared Node = shared Node("start", Some(end), Some(weak(end)));
    println("${last(start).name} ${start.up?.get()?.name?.clone() ?: "none"}");
    book: shared Item = shared Book("Rob", 40);
    shop: Shop = Shop(List.of(book, shared Item("pen")), kept(book));
    println("${shop.total()} ${priceOf(shop.best)} ${shop.best.name}");
    lent: weak Item = weak(book);
    println("${lent.get()?.price() ?: 0} ${book is Book}");
    maybe: shared User? = Some(user);
    println("${maybe} ${maybe == None}");
    pair: (shared User, Int) = (user, 2);
    println("${pair.0.name} ${pair}");
    log: shared Log = shared Log("log");
    kept: List<shared Log> = List.of(log, log);
    println("${kept.size()} ${log.text}");
    mut index: Map<shared User, Int> = Map.empty();
    index.put(user, 1);
    println("${index.get(other) ?: 0}");
}
"#,
    // the end of the objects whose class is not known, their parts that are given away, and their handles
    r#"
open class Base : Droppable {
    name: String;

    Base(name: String) {
        this.name = name;
    }

    open fun hello(): String { return "base ${name}"; }
    override mut fun drop(): Unit { println("drop ${name}"); }
}
class Child : Base {
    name: String;
    age: Int;

    Child(name: String, age: Int) {
        super(name.clone());
        this.name = name;
        this.age = age;
    }

    override fun hello(): String { return "child ${age}"; }
}
interface Door { fun knock(): String; }
class Wood : Door { id: Int; Wood(id: Int) { this.id = id; } override fun knock(): String { return "wood ${id}"; } }
class Iron : Door { id: String; Iron(id: String) { this.id = id; } override fun knock(): String { return "iron ${id}"; } }
open class Parcel { title: String; inside: List<String>; size: (String, Int); note: String?; Parcel(title: String, inside: List<String>, size: (String, Int), note: String?) { this.title = title; this.inside = inside; this.size = size; this.note = note; } }
class Gift : Parcel { from: String; Gift(title: String, from: String) { super(move title, List.of("ribbon"), ("small", 1), Some("hi")); this.from = from; } }
enum Holder { Empty, One(door: Door), Two(left: Door, right: shared Door); }
data class House(front: Door, side: Door?, mut last: weak Door?);
data class Chain(value: Door, next: Chain?);
fun pick(n: Int): Door { return if (n == 0) { Wood(4) } else { Iron("x") }; }
fun opened(move parcel: Parcel, full: Bool): String {
    if (full) {
        words: List<String> = parcel.inside;
        return "${words} ${parcel.title}";
    }
    return parcel.title;
}
fun halves(move parcel: Parcel): (String, Int) { return parcel.size; }
fun noted(move parcel: Parcel): String { return parcel.note ?: "nothing"; }
fun first(move house: House): Door { return house.front; }
fun handle(n: Int): shared Door { return if (n == 0) { shared Wood(7) } else { shared Iron("s") }; }
fun knocked(door: shared Door): String { return door.knock(); }
fun wood(door: Door): Int { return if (door is Wood) { door.id } else { 0 }; }
fun main(): Unit {
    a: Base = Base("a");
    b: Base = Child("b", 3);
    println("${a.hello()} ${b.hello()}");
    many: List<Base> = List.of(Base("c"), Child("d", 1));
    println("${many.size()}");
    lent: shared Base = shared Child("e", 2);
    println(lent.hello());
    println("${opened(Parcel("p", List.of("x"), ("big", 2), None), true)} ${opened(Gift("g", "me"), false)}");
    println("${halves(Gift("h", "me"))} ${noted(Gift("i", "me"))} ${noted(Parcel("q", List.empty(), ("", 0), None))}");
    house: House = House(pick(0), Some(pick(1)), None);
    println("${house.side?.knock() ?: "none"} ${house.last == None}");
    println(first(move house).knock());
    holders: List<Holder> = List.of(Holder.Empty, Holder.One(pick(1)), Holder.Two(pick(0), handle(0)));
    for (holder: Holder in holders) {
        match (holder) {
            Holder.Empty -> println("empty"),
            Holder.One(door) -> println(door.knock()),
            Holder.Two(left, right) -> println("${left.knock()} ${knocked(right)}")
        }
    }
    chain: Chain = Chain(pick(0), Some(Chain(pick(1), None)));
    println("${chain.value.knock()} ${chain.next?.value?.knock() ?: "end"}");
    mut door: shared Door = handle(0);
    println("${wood(door)} ${door is Wood}");
    door = handle(1);
    println("${knocked(door)} ${door is Wood} ${wood(pick(0))}");
    exact: shared Wood = shared Wood(8);
    println("${knocked(exact)} ${exact.id}");
    maybe: shared Door? = if (exact.id > 7) { Some(exact) } else { None };
    println("${maybe is Wood} ${maybe?.knock() ?: "none"}");
    if (maybe is Wood) { println("${maybe.id}"); }
    far: weak Door = weak(exact);
    near: shared Door? = far.get();
    println(near?.knock() ?: "gone");
}
"#,
    // the changes of type, and what an open class does for the objects that are exactly of this class
    r#"
interface Any2 { fun id(): Int; move fun give(extra: String, times: Int): String; }
open class Point : Clonable, Equatable, Hashable {
    x: Int;
    tag: String;

    Point(x: Int, tag: String) {
        this.x = x;
        this.tag = tag;
    }

    open override fun clone(): Point { return Point(x, tag.clone()); }
    override fun equals(other: Point): Bool { return x == other.x; }
    override fun hash(): Long { return x.toLong(); }
    override fun toString(): String { return "point ${x}"; }
    open move fun give(extra: String, times: Int): String { return "${tag}${extra}${times}"; }
}
class Deep : Point {
    x: Int;
    tag: String;
    z: List<Int>;

    Deep(x: Int, tag: String, z: List<Int>) {
        super(x, tag.clone());
        this.x = x;
        this.tag = tag;
        this.z = z;
    }

    override fun clone(): Deep { return Deep(x, tag.clone(), z.clone()); }
    override move fun give(extra: String, times: Int): String { return "${tag} deep ${extra} ${z}"; }
}
class One : Any2 {
    text: String;

    One(text: String) {
        this.text = text;
    }

    override fun id(): Int { return 1; }
    override move fun give(extra: String, times: Int): String { return "${text}${extra}${times}"; }
}
class Two : Any2 {
    mut n: Int;

    Two(n: Int) {
        this.n = n;
    }

    override fun id(): Int { return n; }
    override move fun give(extra: String, times: Int): String { return extra.clone(); }
}
data class Link(name: String, next: Link?);
open class Train { first: Link; label: String; Train(first: Link, label: String) { this.first = first; this.label = label; } }
class Fast : Train { speed: Int; name: String; Fast(speed: Int, name: String) { super(Link(name.clone(), Some(Link("second", None))), name.clone()); this.speed = speed; this.name = name; } }
fun any(n: Int): Any2 { return if (n == 0) { One("one") } else { Two(n) }; }
fun textOf(item: Any2): Int { return (item as One).text.length(); }
fun more(mut item: Any2): Unit { if (item is Two) { item.n = item.n + 1; } }
fun best(item: Any2?): Int { if (item is Two) { return item.n; } return item?.id() ?: 0; }
fun second(move train: Train, all: Bool): String {
    if (all) {
        rest: Link? = train.first.next;
        return rest?.name?.clone() ?: "last";
    }
    return train.label;
}
fun known(point: shared Point): Int { return if (point is Deep) { point.z.size() } else { 0 }; }
fun two(item: shared Any2): Int { return (item as Two).n; }
fun maker(item: shared Any2): () -> Int { return () -> item.id(); }
fun main(): Unit {
    a: Any2 = any(0);
    println("${textOf(a)}");
    one: One = a as One;
    println(one.text);
    println(any(0).give("+", 3));
    println(any(5).give("+", 3));
    mut changing: Any2 = any(6);
    more(mut changing);
    println("${changing.id()} ${best(any(9))} ${best(any(0))} ${best(None)}");
    points: List<Point> = List.of(Point(1, "a"), Deep(2, "b", List.of(1, 2)));
    copy: List<Point> = points.clone();
    println("${points} ${copy == points} ${points.contains(Point(2, "z"))}");
    mut seen: Map<Point, Int> = Map.empty();
    seen.put(Point(1, "a"), 1);
    seen.put(Deep(2, "b", List.empty()), 2);
    println("${seen.get(Point(2, "")) ?: 0} ${seen.size()}");
    for (move point: Point in move copy) { println(point.give("!", 2)); }
    println("${second(Fast(3, "fast"), true)} ${second(Fast(3, "fast"), false)} ${second(Train(Link("x", None), "slow"), true)}");
    shape: shared Point = shared Deep(4, "s", List.of(7));
    println("${known(shape)} ${shape} ${shape == shared Point(4, "t")}");
    exact: shared Deep = shape as shared Deep;
    println("${exact.z}");
    item: shared Any2 = shared Two(12);
    println("${two(item)} ${maker(item)()}");
    pair: (Any2, Any2?) = (One("p"), Some(Two(3)));
    println("${pair.0.id()} ${pair.1?.id() ?: 0}");
    listed: List<(Point, Int)> = List.of((Deep(5, "d", List.empty()), 1), (Point(6, "e"), 2));
    println("${listed} ${listed.clone().size()}");
}
"#,
    // the handles of lists and of values that are copied
    r#"
data class Spot(x: Int, y: Int) : Copy;
data class Keep(name: String, inner: shared Spot, f: () -> Int);
data class Wide(name: String, inside: shared Keep);
fun firstOf(all: shared List<Int>): Int { return all.get(0); }
fun near(wide: Wide): Int { return wide.inside.inner.x + wide.name.length(); }
fun given(items: List<shared Spot>): view (shared Spot) { return items.get(0); }
fun main(): Unit {
    all: shared List<Int> = shared List.of(3, 4);
    more: shared List<Int> = all;
    println("${firstOf(more)} ${all.size()} ${all}");
    spot: shared Spot = shared Spot(1, 2);
    copy: Spot = spot.clone();
    println("${copy.x} ${spot}");
    keep: shared Keep = shared Keep("k", spot, () -> 3);
    println("${near(Wide("w", keep))} ${keep.name}");
    println("${given(List.of(spot)).y}");
}
"#,
    // the functions that yield
    r#"
data class Item(name: String, sizes: List<Int>);
class Store {
    items: List<Item>;
    users: List<shared Item>;

    Store(items: List<Item>, users: List<shared Item>) {
        this.items = items;
        this.users = users;
    }

    fun each(): yields view Item { for (item: Item in items) { yield item; } }
    fun lists(): yields view List<Int> { for (item: Item in items) { yield item.sizes; } }
    fun handles(): yields view (shared Item) { for (user: shared Item in users) { yield user; } }
}
fun numbers(n: Int): yields Int { for (i: Int in 0..n) { yield i; } }
fun total(store: Store, weights: List<Int>): Int {
    mut sum: Int = weights.get(0);
    for (item: Item in store.each()) {
        for (i: Int in numbers(weights.size())) { sum = sum + weights.get(i) * item.sizes.get(0); }
    }
    return sum + weights.get(1);
}
fun sums(store: Store): Int {
    mut sum: Int = 0;
    for (sizes: List<Int> in store.lists()) {
        for (i: Int in 0..sizes.size()) { sum = sum + sizes.get(i); }
    }
    return sum;
}
fun longest(store: Store): Int {
    mut best: view List<Int> = store.items.get(0).sizes;
    for (item: Item in store.each()) {
        if (item.sizes.size() > best.size()) { best = item.sizes; }
    }
    return best.size() + best.get(0);
}
fun filled(mut all: List<Int>): Unit {
    all.set(0, 9);
    for (i: Int in numbers(all.size())) { all.set(i, all.get(i) + i); }
    for (i: Int in numbers(2)) { all.add(i); }
}
fun lastUser(store: Store): String {
    mut found: view (shared Item) = store.users.get(0);
    for (user: shared Item in store.handles()) { found = user; }
    return found.name.clone();
}
fun main(): Unit {
    store: Store = Store(List.of(Item("a", List.of(1, 2)), Item("b", List.of(3, 4, 5))), List.of(shared Item("c", List.of(1)), shared Item("d", List.of(2))));
    println("${total(store, List.of(1, 2))} ${sums(store)} ${longest(store)} ${lastUser(store)}");
    mut all: List<Int> = List.of(1, 2, 3);
    filled(mut all);
    println("${all}");
}
"#,
    include_str!("../run/yields.rob"),
    include_str!("../run/yields_changes.rob"),
    include_str!("../run/yields_exits.rob"),
    include_str!("../run/yields_interfaces.rob"),
    include_str!("../run/yields_optional.rob"),
    include_str!("../run/yields_trees.rob"),
    // the threads, the locks and the parallel loops
    r#"
class Oops : Error { text: String; Oops(text: String) { this.text = text; } override fun message(): String { return text.clone(); } }
class Memo {
    name: String;
    last: Cell<String> = Cell("none");
    count: Cell<Int> = Cell(0);
    all: Cell<List<String>> = Cell(List.empty());

    Memo(name: String) {
        this.name = name;
    }

    fun note(text: String): Unit {
        count.set(count.get() + 1);
        last.set(text.clone());
        all.getMut().add(text.clone());
    }
}
data class Child(name: String, parent: weak Memo?, tags: Mutex<List<String>>);
data class Numbers(small: Atomic<Byte>, flag: Atomic<Bool>, real: Atomic<Double>, letter: Atomic<Char>);
fun size(text: String): Int throws Oops {
    if (text.isEmpty()) { throw Oops("empty"); }
    return text.length();
}
fun later(yes: Bool): Task<String>? { return if (yes) { spawn(() -> "later".toUpperCase()) } else { None }; }
fun texts(memo: shared Memo): Unit {
    child: Child = Child("c", weak(memo), Mutex(List.of("t")));
    println("${memo.count} ${memo.last} ${memo.all} ${child.tags}");
    handle: weak Memo = weak(memo);
    println("${handle} ${handle.get()?.name ?: "gone"}");
    task: Task<Int> = spawn(() -> 4);
    println("${task}");
}
fun numbers(n: Numbers): Unit {
    n.small.add(3);
    n.real.add(0.5);
    n.real.set(n.real.get() * 2.0);
    println("${n.flag.swap(true)} ${n.flag.compareAndSet(true, false)} ${n.flag}");
    println("${n.small.get()} ${n.real.swap(1.5)} ${n.real.compareAndSet(1.5, 2.5)} ${n.letter.get()}");
}
fun scaled(mut values: List<Double>, by: List<Double>): Double {
    parallel for (i: Int in 0..values.size()) { values.set(i, values.get(i) * by.get(i % by.size())); }
    total: Atomic<Double> = Atomic(0.0);
    parallel for (value: Double in values) { total.add(value); }
    return total.get();
}
fun first(names: List<String>): Int throws Oops {
    seen: Mutex<Int> = Mutex(0);
    parallel for (name: String in names) {
        parallel for (i: Int in 0..name.length()) { if (i == 9) { throw Oops("long ${name}"); } }
        if (name == "stop") { throw Oops("stop"); }
        n: Int = try size(name);
        seen.getMut() += n;
    }
    return seen.get();
}
fun main(): Unit {
    memo: shared Memo = shared Memo("m");
    memo.note("a");
    memo.note("b");
    texts(memo);
    numbers(Numbers(Atomic(1), Atomic(false), Atomic(0.25), Atomic('x')));
    found: Task<String>? = later(true);
    if (found != None) { println(found.join()); }
    println("${later(false) == None}");
    lost: Task<Int, Oops> = spawn(() -> size(""));
    kept: Task<Int, Oops> = spawn(() -> size("four"));
    try { println("${try kept.join()}"); } catch (e: Oops) { println(e.message()); }
    mut values: List<Double> = List.filled(100, 1.0);
    println("${scaled(mut values, List.of(1.0, 3.0))}");
    mut cells: Array<Int, 4> = Array.filled(2);
    parallel for (mut cell: Int in mut cells) { cell += 1; }
    mut large: Array<Long, 100> = Array.filled(2);
    parallel for (mut cell: Long in mut large) { cell += 1; }
    println("${cells.get(3)} ${large.get(99)}");
    try { println("${try first(List.of("a", "bc"))}"); println("${try first(List.of("a", "", "stop"))}"); }
    catch (e: Oops) { println(e.message()); }
    range: Range = 2..5;
    parallel for (i: Int in range) { println(if (i > 2) { "large" } else { "small" }.substring(0, 0)); }
}
"#,
    include_str!("../run/async.rob"),
    include_str!("../run/droppable_lambdas.rob"),
    include_str!("../run/lent_copies.rob"),
    include_str!("../run/parallel.rob"),
    include_str!("../run/threads.rob"),
    include_str!("../run/threads_java.rob"),
    r#"// The functions of C, the files and the web pages.
private native fun small(a: Byte, b: Short, c: Bool, d: Int, e: Float): Short;
private native fun isRight(mut value: Bool, mut count: Long): Bool;
private native fun each(one: (Byte, String?, Pointer?) -> Bool, other: ((Int) -> Unit)?, text: String): String?;
private native fun later(work: (() -> Pointer?)?): Pointer?;
private native fun names(first: String, second: String?): Unit;
private native fun size(text: String): Byte;

length: Int = size("abc").toInt() + 1;
WORK: () -> Pointer? = () -> Pointer.at(3);
fixed: Pointer? = Pointer.at(0);

class Counter {
    mut count: Int = 0;
    mut fun run(limit: Int): Bool {
        for (i: Int in 0..limit) {
            found: String? = each((_1: Byte, name: String?, _3: Pointer?) -> {
                count += i;
                return name == None;
            }, None, "${i}");
            if (found != None && found.isEmpty()) { return true; }
        }
        return false;
    }
}

fun numbers(): yields Int {
    yield 1;
    later(None);
    yield 2;
}

fun copy(from: String, to: String): Int throws IoError {
    mut input: File = try File.open(from);
    mut output: File = try File.append(to);
    mut count: Int = 0;
    mut line: String? = try input.readLine();
    while (line != None) {
        try output.writeLine(line);
        try output.write("-");
        count += 1;
        line = try input.readLine();
    }
    try output.flush();
    for (other: String in try (try File.open(to)).lines()) { println("${other} ${output}"); }
    if (count == 0) { throw IoError("empty"); }
    return count;
}

async fun page(url: String): Int throws HttpError {
    text: String = try await Http.get(url);
    return text.length();
}

async fun main(): Unit {
    println("${small(1, 2, true, 4, 1.5)} ${length} ${fixed} ${Pointer.at(5000000000)}");
    mut isDone: Bool = false;
    mut count: Long = 3;
    println("${isRight(mut isDone, mut count)} ${isDone} ${count}");
    mut counter: Counter = Counter();
    println("${counter.run(3)}");
    mut total: Int = 0;
    other: ((Int) -> Unit)? = Some((n: Int) -> { println("${n}"); });
    each((b: Byte, _2: String?, _3: Pointer?) -> { total += b.toInt(); return true; }, other, "x");
    println("${later(WORK)} ${later(None) == None} ${total}");
    mut text: String? = "a";
    for (n: Int in numbers()) {
        names("n${n}", text);
        found: Pointer? = later(() -> { total += n; return Pointer.at(0); });
        if (found != None) { break; }
        text = None;
    }
    files: List<File?> = List.empty();
    addresses: (Pointer?, File?) = (Pointer.at(total.toLong()), None);
    println("${addresses.0} ${files.size()} ${addresses.1 == None}");
    try {
        println("${File.exists("a.txt")} ${try copy("a.txt", "b.txt")}");
        try File.delete("b.txt");
        println("${try await page("http://localhost")}");
    } catch (e: IoError) {
        println(e.message());
    } catch (e: HttpError) {
        println(e.message());
    }
}
"#,
    r#"// A server, whose answers take values out of what stays after a panic.
private native fun each(work: (Int) -> Int): Int;

class Stop : Error { why: String; Stop(why: String) { this.why = why; } override fun message(): String { return why.clone(); } }
data class Item(mut name: String, mut parts: List<String>, mut next: String?) : Clonable;
interface Shape { fun area(): Int; }
class Square : Shape { side: Int; Square(side: Int) { this.side = side; } override fun area(): Int { return side * side; } }

fun renew(move item: Item): Item { return item; }

class State {
    mut items: List<Item> = List.empty();
    mut last: Item = Item("a", List.empty(), None);
    mut shape: Shape = Square(1);
    mut work: (String) -> String = (text: String) -> text.clone();
    mut pair: (String, Int) = ("a", 1);

    mut fun change(name: String): Unit {
        last.name = "${name}!";
        last.next = Some(name.clone());
        last.next = None;
        old: Item = last;
        last = Item(move old.name, move old.parts, None);
        shape = Square(name.length());
        pair = (name.clone(), pair.1 + 1);
        start: String = name.clone();
        work = move (text: String) -> "${start} ${text}";
        last = renew(move last);
        items.add(last.clone());
    }

    mut fun rest(): String throws Stop {
        if (items.isEmpty()) { throw Stop("nothing"); }
        found: Item = items.removeLast();
        last.parts = List.of(move found.name);
        text: String = last.name;
        last.name = work(text) + "${shape.area()}";
        return text;
    }
}

fun answer(mut state: State, request: HttpRequest): HttpResponse {
    state.change(request.param("name") ?: request.header("x-name") ?: "none");
    for (part: String in request.parts()) { state.last.parts.add(part.clone()); }
    total: Int = each((n: Int) -> { state.pair.1 += n; return n; });
    try {
        return HttpResponse(200 + total, try state.rest());
    } catch (e: Stop) {
        return HttpResponse(500, e.message());
    }
}

fun main(): Unit {
    mut state: State = State();
    try {
        try HttpServer.listen(8080, (request: HttpRequest) -> answer(mut state, request));
    } catch (e: HttpError) {
        println(e.message());
    }
}
"#,
    r#"// The same with threads.
class State {
    mut names: List<String>;

    State(names: List<String>) {
        this.names = names;
    }

    mut fun change(): Unit {
        names = longer(move names);
        old: List<String> = names;
        names = List.of("${old.size()}");
    }
}

fun longer(move names: List<String>): List<String> { return names.append("a"); }

fun main(): Unit {
    mut state: State = State(List.empty());
    println("${spawn(() -> 1).join()}");
    try {
        try HttpServer.listen(8080, (request: HttpRequest) -> {
            state.change();
            return HttpResponse(200, "${state.names} ${request.path}");
        });
    } catch (e: HttpError) {
        println(e.message());
    }
}
"#,
    include_str!("../run/files.rob"),
    include_str!("../run/http_values.rob"),
    include_str!("../run/native.rob"),
    include_str!("../server.rob"),
    include_str!("../server_threads.rob"),
];
