//! Builds programs with the real `rob` binary, and runs them.

use std::collections::BTreeMap;
use std::env;
use std::env::consts::EXE_SUFFIX;
use std::fmt::Write;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write as _};
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::LazyLock;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// An empty folder for one test.
fn folder(name: &str) -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn rob(folder: &PathBuf, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
    command.current_dir(folder).args(args).output().unwrap()
}

/// Checks that the command fails with this code and this message, and writes nothing else.
fn refuse(name: &str, source: &str, code: i32, message: &str) {
    let folder = folder(name);
    fs::write(folder.join("a.rob"), source).unwrap();
    let output = rob(&folder, &["build", "a.rob"]);
    assert_eq!(String::from_utf8_lossy(&output.stderr), message, "{source}");
    assert_eq!(output.status.code(), Some(code), "{source}");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "{source}");
}

/// Builds a program that also stops at a memory error, or at the end if it did not free all its
/// memory. Gives what it writes.
fn run(name: &str, source: &str) -> String {
    run_with(name, source, &[])
}

/// Like `run`, with more variables in the environment of the program.
fn run_with(name: &str, source: &str, environment: &[(&str, &str)]) -> String {
    let folder = build(name, source);
    // What the user types. It is not UTF-8 text.
    let input = folder.join("input.txt");
    fs::write(&input, b"Ada\r\nb\xFFb\n\nend").unwrap();
    let mut command = Command::new(folder.join("a"));
    // What is freed gets other values, so that a program that still reads it gives a wrong result.
    let fill = "max_free_fill_size=1000000:free_fill_byte=221";
    command
        .env("ASAN_OPTIONS", fill)
        .envs(environment.iter().copied())
        .current_dir(&folder)
        .stdin(File::open(&input).unwrap());
    let output = command.output().unwrap();
    let mut text = String::from_utf8(output.stdout).unwrap();
    let errors = String::from_utf8(output.stderr).unwrap();
    if !errors.is_empty() {
        write!(text, "--- errors\n{errors}").unwrap();
    }
    writeln!(text, "--- code {}", output.status.code().unwrap()).unwrap();
    text
}

/// Windows only runs an `.exe`, so it has no script.
#[cfg(windows)]
static LINKER: LazyLock<PathBuf> = LazyLock::new(|| folder("linker"));

/// The folder of the script that `rob` finds instead of the real linker.
#[cfg(unix)]
static LINKER: LazyLock<PathBuf> = LazyLock::new(|| {
    let folder = folder("linker");
    let linker = folder.join("cc");
    let path = env::var("PATH").unwrap();
    let script = format!(
        "#!/bin/sh\nPATH='{path}' exec cc -fsanitize=address,undefined -Wall -Werror \"$@\"\n"
    );
    fs::write(&linker, script).unwrap();
    fs::set_permissions(&linker, fs::Permissions::from_mode(0o755)).unwrap();
    folder
});

/// Builds the program `a` that `run` describes, and gives its folder.
fn build(name: &str, source: &str) -> PathBuf {
    let folder = folder(&format!("run_{name}"));
    fs::write(folder.join("a.rob"), source).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
    command.current_dir(&folder).args(["build", "a.rob"]);
    let folders = env::var_os("PATH").unwrap();
    let folders = [LINKER.clone()]
        .into_iter()
        .chain(env::split_paths(&folders));
    let path = env::join_paths(folders).unwrap();
    // What it keeps is of no use for the person who runs the tests.
    let command = command.env("PATH", path).env("XDG_CACHE_HOME", &*LINKER);
    let output = command.output().unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name}: {errors}");
    folder
}

/// What the last build compiled is used again, unless it changed.
#[test]
fn compiled_code_is_kept() {
    type Files = BTreeMap<PathBuf, SystemTime>;
    fn files(folder: &Path, found: &mut Files) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true => files(&path, found),
                false => {
                    let time = fs::metadata(&path).unwrap().modified().unwrap();
                    found.insert(path, time);
                }
            }
        }
    }
    let folder = folder("kept");
    let cache = folder.join("cache");
    let run = |last: &str| {
        // Enough functions for several parts.
        let mut source = String::from("fun main(): Unit {\n");
        for index in 0..200 {
            writeln!(source, "    f{index}();").unwrap();
        }
        source += "}\n";
        for index in 0..199 {
            writeln!(
                source,
                "fun f{index}(): Unit {{ if ({index} > 198) {{ println(\"a\"); }} }}"
            )
            .unwrap();
        }
        writeln!(source, "fun f199(): Unit {{ println(\"{last}\"); }}").unwrap();
        fs::write(folder.join("a.rob"), source).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
        command.current_dir(&folder).args(["run", "a.rob"]);
        let output = command.env("XDG_CACHE_HOME", &cache).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stderr), "");
        assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{last}\n"));
        let mut found = Files::new();
        if cache.is_dir() {
            files(&cache, &mut found);
        }
        found
    };
    let first = run("one");
    assert!(first.len() > 4, "{first:?}");
    assert_eq!(run("one"), first);
    // Only the part that changed is made again, and the old one goes away.
    let second = run("two");
    assert_eq!(second.len(), first.len());
    let same = first
        .iter()
        .filter(|(path, time)| second.get(*path) == Some(time));
    assert_eq!(same.count(), first.len() - 1);
    // Damaged files are made again.
    for file in second.keys() {
        fs::write(file, "nothing").unwrap();
    }
    let again = run("two");
    assert!(again.keys().eq(second.keys()));
    assert!(again
        .keys()
        .all(|file| fs::metadata(file).unwrap().len() > 100));
    assert_eq!(run("two"), again);
    // Without a place for it, the program still works.
    fs::remove_dir_all(&cache).unwrap();
    fs::write(&cache, "").unwrap();
    assert!(run("three").is_empty());
}

/// The programs of `tests/run`, and the examples.
#[test]
fn programs() {
    let crates = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut paths = Vec::new();
    for folder in ["tests/run", "../../examples"] {
        let files = fs::read_dir(crates.join(folder)).unwrap();
        paths.extend(files.map(|file| file.unwrap().path()));
    }
    // `web` and `server_example` run these.
    let is_program = |path: &PathBuf| path.extension().is_some_and(|end| end == "rob");
    let others = ["20_async_fetch.rob", "21_http_server.rob"];
    paths.retain(|path| is_program(path) && !others.iter().any(|name| path.ends_with(name)));
    paths.sort();
    let name = |path: &PathBuf| path.file_stem().unwrap().to_string_lossy().into_owned();

    // Several programs at the same time.
    let next = AtomicUsize::new(0);
    let work = || {
        let mut results = Vec::new();
        while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
            let source = fs::read_to_string(path).unwrap();
            results.push((path, run(&name(path), &source)));
        }
        results
    };
    let count = thread::available_parallelism().map_or(1, |count| count.get().min(8));
    let results = thread::scope(|scope| {
        let threads: Vec<_> = (0..count).map(|_| scope.spawn(work)).collect();
        let results = threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap());
        results.collect::<Vec<_>>()
    });
    assert_eq!(results.len(), paths.len());
    for (path, mut result) in results {
        if cfg!(windows) {
            // Windows already refuses to open a folder.
            result = result.replace("cannot open '.': Is", "cannot read '.': Is");
        }
        insta::assert_snapshot!(name(path), result);
    }
}

/// A server for one test. It answers with the path of the page, as the proxy of the program.
#[test]
fn web() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = format!("http://{}", server.local_addr().unwrap());
    thread::spawn(move || {
        for client in server.incoming() {
            let mut client = client.unwrap();
            let mut line = String::new();
            BufReader::new(&client).read_line(&mut line).unwrap();
            let url = line.split(' ').nth(1).unwrap();
            let (code, body) = match url.rsplit('/').next().unwrap() {
                "none" => ("404 Not Found", b"lost".to_vec()),
                "bytes" => ("200 OK", b"\xFF".to_vec()),
                _ => ("200 OK", format!("<{url}> \u{e9}").into_bytes()),
            };
            let length = body.len();
            let head =
                format!("HTTP/1.1 {code}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
            client.write_all(head.as_bytes()).unwrap();
            client.write_all(&body).unwrap();
        }
    });
    let example = include_str!("../../../examples/20_async_fetch.rob");
    let example = example.replace("https://", "http://");
    let environment = [("http_proxy", &proxy[..]), ("no_proxy", "")];
    let result = run_with("web_example", &example, &environment);
    // `<http://example.com/> é`, and the same with `.org`.
    assert_eq!(result, "total bytes = 46\n--- code 0\n");
    let missing = example.replace("example.org/", "example.org/none");
    let result = run_with("web_missing", &missing, &environment);
    assert_eq!(
        result,
        "failed to fetch http://example.org/none\n--- code 0\n"
    );

    let source = r#"
async fun main(): Unit {
    urls: List<String> = List.of("http://a.b/c", "http://a.b/none", "http://a.b/bytes", "file:///a", "a\u{0}");
    for (url: String in urls) {
        try { println(try await Http.get(url)); } catch (e: HttpError) { println(e.message()); }
    }
}
"#;
    let result = run_with("web_errors", source, &environment);
    let lines: Vec<&str> = result.lines().collect();
    assert_eq!(lines.len(), 6, "{result}");
    assert_eq!(lines[0], "<http://a.b/c> \u{e9}");
    let lost = "cannot get 'http://a.b/none': the server answered 404";
    assert_eq!(lines[1], lost);
    let bytes = "cannot get 'http://a.b/bytes': it is not UTF-8 text";
    assert_eq!(lines[2], bytes);
    // The end comes from libcurl, and changes with its version.
    assert!(lines[3].starts_with("cannot get 'file:///a': "), "{result}");
    assert_eq!(lines[4], "cannot get an address that contains a zero");
}

/// A program that answers requests, until the end of the test.
struct Server {
    program: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

/// A port that nobody uses. The system could give the same one to two tests, or to a client, so these
/// are smaller than those that it gives.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(20_000);
    loop {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

impl Server {
    fn start(folder: &Path, port: u16) -> Server {
        fs::write(folder.join("port.txt"), port.to_string()).unwrap();
        let program = Command::new(folder.join("a"))
            .current_dir(folder)
            // A panic loses the memory of its request.
            .env("ASAN_OPTIONS", "detect_leaks=0")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Server { program, port }
    }

    fn connect(&self) -> TcpStream {
        let start = Instant::now();
        loop {
            match TcpStream::connect(("127.0.0.1", self.port)) {
                Ok(client) => {
                    let time = Some(Duration::from_secs(20));
                    client.set_read_timeout(time).unwrap();
                    return client;
                }
                Err(error) => assert!(start.elapsed().as_secs() < 20, "{error}"),
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Everything that the server answers until it closes the connection, without the dates.
    fn send(&self, request: &str) -> String {
        let mut client = self.connect();
        client.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        let lines = answer.split("\r\n");
        let lines: Vec<_> = lines.filter(|line| !line.starts_with("date: ")).collect();
        lines.join("\n")
    }

    /// The code of the end, and what the program wrote in its errors.
    fn wait(mut self) -> (Option<i32>, String) {
        let code = self.program.wait().unwrap().code();
        let mut errors = String::new();
        let mut from = self.program.stderr.take().unwrap();
        from.read_to_string(&mut errors).unwrap();
        (code, errors)
    }
}

const LAST: &str = "Host: a\r\nConnection: close\r\n\r\n";

#[test]
fn server() {
    let folder = build("server", include_str!("server.rob"));
    let server = Server::start(&folder, free_port());
    let get = |path: &str| server.send(&format!("GET {path} HTTP/1.1\r\n{LAST}"));
    let head = |status: &str, length: usize| {
        format!(
            "HTTP/1.1 {status}\ncontent-type: text/plain; charset=utf-8\n\
             content-length: {length}\nconnection: close\n\n"
        )
    };

    assert_eq!(get("/hi/a%20b?q=c+d"), head("200 OK", 13) + "[hi, a b] c d");
    assert_eq!(
        get("/none"),
        "HTTP/1.1 204 No Content\nconnection: close\n\n"
    );
    let failed = head("500 Internal Server Error", 21) + "Internal Server Error";
    assert_eq!(get("/bad"), failed);
    let answer = server.send(&format!("HEAD / HTTP/1.1\r\n{LAST}"));
    assert_eq!(answer, head("200 OK", 4));

    // Three requests in one connection. The second one panics after it changed the list.
    let answer = server.send(&format!(
        "POST /add HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n\
         2\r\nab\r\n1;x=y\r\nc\r\n0\r\n\r\n\
         GET /panic HTTP/1.1\r\nHost: a\r\n\r\n\
         POST /add HTTP/1.1\r\nContent-Length: 1\r\n{LAST}d"
    ));
    let answers: Vec<_> = answer.split("HTTP/1.1 ").skip(1).collect();
    assert_eq!(answers.len(), 3, "{answer}");
    assert!(answers[0].starts_with("201 Created\n"), "{answer}");
    assert!(answers[0].ends_with("\nx-size: 1\n\n[abc]"), "{answer}");
    assert!(answers[1].starts_with("500 "), "{answer}");
    assert!(answers[2].ends_with("[abc, before, d]"), "{answer}");

    // More clients than the server reads at the same time.
    let mut many: Vec<_> = (0..300).map(|_| server.connect()).collect();
    for client in &mut many {
        let request = b"GET /none HTTP/1.1\r\nHost: a\r\n\r\n";
        client.write_all(request).unwrap();
    }
    for client in &mut many {
        let mut start = [0; 12];
        client.read_exact(&mut start).unwrap();
        assert_eq!(&start, b"HTTP/1.1 204");
    }

    // A client that sends nothing more does not stop the others.
    let mut slow = server.connect();
    slow.write_all(b"GET /").unwrap();
    assert!(get("/").starts_with("HTTP/1.1 200 "));

    for (request, status) in [
        ("GET / HTTP/1.1\r\n\r\n", 400),
        ("GET /\r\n\r\n", 400),
        ("GET / HTTP/2.0\r\n\r\n", 505),
        ("GET / HTTP/1.1\r\nHost: a\r\nA : b\r\n\r\n", 400),
        ("GET / HTTP/1.1\r\nHost: a\r\n b\r\n\r\n", 400),
        (
            "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
            400,
        ),
        (
            "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n",
            400,
        ),
        (
            "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 99999999999999999999\r\n\r\n",
            413,
        ),
        (
            "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\nx\r\n",
            400,
        ),
    ] {
        let answer = server.send(request);
        let start = format!("HTTP/1.1 {status} ");
        assert!(answer.starts_with(&start), "{request}: {answer}");
    }

    // The port is used.
    let second = Command::new(folder.join("a"))
        .current_dir(&folder)
        .output()
        .unwrap();
    let message = String::from_utf8(second.stdout).unwrap();
    let start = format!("cannot use the port '{}': ", server.port);
    assert!(message.starts_with(&start), "{message}");

    // This panic comes while the list is out of its place.
    assert_eq!(get("/taken"), failed);
    let (code, errors) = server.wait();
    assert_eq!(code, Some(101));
    assert_eq!(
        errors,
        "the status 99 does not exist: the client receives 500\n\
         panic in 'answer': there is no element 9 in a list of 2 elements\n\
         panic in 'answer': there is no element 9 in a list of 3 elements\n"
    );
}

/// A list could still have the object that was ending, so the server cannot go on.
#[test]
fn server_drop() {
    let source = r#"
class Door : Droppable {
    id: Int;

    Door(id: Int) {
        this.id = id;
    }

    override mut fun drop(): Unit { println("${10 / id}"); }
}
class Doors { mut all: List<Door> = List.empty(); }
fun answer(mut doors: Doors): HttpResponse {
    doors.all.add(Door(5));
    doors.all.add(Door(0));
    doors.all.clear();
    return HttpResponse(200);
}
fun port(): Int throws IoError {
    mut file: File = try File.open("port.txt");
    text: String = try file.readAll();
    return text.toInt();
}
fun main(): Unit {
    mut doors: Doors = Doors();
    try {
        try HttpServer.listen(try port(), (r: HttpRequest) -> answer(mut doors));
    } catch (e: Error) {
        println(e.message());
    }
}
"#;
    let folder = build("server_drop", source);
    let server = Server::start(&folder, free_port());
    let answer = server.send(&format!("GET / HTTP/1.1\r\n{LAST}"));
    assert!(answer.starts_with("HTTP/1.1 500 "), "{answer}");
    let (code, errors) = server.wait();
    assert_eq!(code, Some(101));
    assert_eq!(errors, "panic in 'Door.drop': division by zero\n");
}

#[test]
fn server_example() {
    let port = free_port();
    let example = include_str!("../../../examples/21_http_server.rob");
    let folder = build(
        "server_example",
        &example.replace("8080", &port.to_string()),
    );
    let server = Server::start(&folder, port);
    let ask = |method: &str, path: &str, body: &str| {
        let length = body.len();
        let request =
            format!("{method} {path} HTTP/1.1\r\nContent-Length: {length}\r\n{LAST}{body}");
        let answer = server.send(&request);
        let (head, body) = answer.split_once("\n\n").unwrap();
        format!("{} {body}", &head[9..12])
    };
    assert_eq!(ask("POST", "/tasks", "write the tests"), "201 added\n");
    assert_eq!(ask("POST", "/tasks", "rest"), "201 added\n");
    assert_eq!(ask("POST", "/tasks", ""), "400 a task needs a text\n");
    assert_eq!(ask("GET", "/", ""), "200 2 tasks\n");
    assert_eq!(ask("GET", "/tasks", ""), "200 write the tests\nrest\n");
    let found = ask("GET", "/tasks?search=the+te", "");
    assert_eq!(found, "200 write the tests\n");
    assert_eq!(ask("DELETE", "/tasks", ""), "404 nothing at /tasks\n");
}

#[test]
fn server_with_threads() {
    let folder = build("server_threads", include_str!("server_threads.rob"));
    let server = Server::start(&folder, free_port());
    let get = |path: &str| {
        let answer = server.send(&format!("GET {path} HTTP/1.1\r\n{LAST}"));
        let (head, body) = answer.split_once("\n\n").unwrap();
        format!("{} {body}", &head[9..12])
    };
    assert_eq!(get("/task"), "200 5");
    assert_eq!(get("/panic"), "500 Internal Server Error");
    assert_eq!(get("/"), "200 105");
    // Nothing could lock the value again.
    assert_eq!(get("/locked"), "500 Internal Server Error");
    let (code, errors) = server.wait();
    assert_eq!(code, Some(101));
    assert_eq!(
        errors,
        "panic in 'answer': no\npanic in 'State.fail': locked\n"
    );
}

/// A panic goes back to the server, but never through the code of C.
#[test]
fn server_with_native() {
    let source = r#"
private native fun ftw(folder: String, each: (String?, Pointer?, Int) -> Int, folders: Int): Int;

fun answer(request: HttpRequest): HttpResponse {
    path: String = request.path.clone();
    mut files: Int = 0;
    ftw(".", (name: String?, info: Pointer?, kind: Int) -> {
        files += 1;
        if (path == "/lambda") { panic("in C"); }
        return 7;
    }, 5);
    if (path == "/after") { panic("after C"); }
    return HttpResponse(200, "${files}");
}

fun port(): Int throws IoError {
    mut file: File = try File.open("port.txt");
    text: String = try file.readAll();
    return text.toInt();
}

fun main(): Unit {
    try {
        try HttpServer.listen(try port(), (r: HttpRequest) -> answer(r));
    } catch (e: HttpError) {
        println(e.message());
    } catch (e: IoError) {
        println(e.message());
    }
}
"#;
    let folder = build("server_native", source);
    let server = Server::start(&folder, free_port());
    let get = |path: &str| {
        let answer = server.send(&format!("GET {path} HTTP/1.1\r\n{LAST}"));
        let (head, body) = answer.split_once("\n\n").unwrap();
        format!("{} {body}", &head[9..12])
    };
    assert_eq!(get("/"), "200 1");
    assert_eq!(get("/after"), "500 Internal Server Error");
    assert_eq!(get("/"), "200 1");
    assert_eq!(get("/lambda"), "500 Internal Server Error");
    let (code, errors) = server.wait();
    assert_eq!(code, Some(101));
    let expected = "panic in 'answer': after C\npanic in 'answer.lambda1': in C\n";
    assert_eq!(errors, expected);
}

/// Calculates with values that are only known when the program runs.
fn calculate(ty: &str, op: &str, a: &str, b: &str) -> String {
    let source = format!(
        "fun f(a: {ty}, b: {ty}): {ty} {{ return a {op} b; }}
         fun main(): Unit {{ println(\"${{f({a}, {b})}}\"); }}"
    );
    run("calculate", &source)
}

#[test]
fn results_that_do_not_fit() {
    for (ty, op, a, b) in [
        ("Byte", "+", "127", "1"),
        ("Short", "-", "-32768", "1"),
        ("Int", "*", "65536", "32768"),
        ("Long", "/", "-9223372036854775808", "-1"),
    ] {
        let expected = "--- errors\npanic in 'f': the result is too large\n--- code 101\n";
        assert_eq!(calculate(ty, op, a, b), expected, "{a} {op} {b}");
    }
    for op in ["/", "%"] {
        let expected = "--- errors\npanic in 'f': division by zero\n--- code 101\n";
        assert_eq!(calculate("Int", op, "1", "0"), expected);
    }
    // This one fits, but the processor refuses it.
    assert_eq!(
        calculate("Int", "%", "-2147483648", "-1"),
        "0\n--- code 0\n"
    );
}

/// Builds a program made for speed, and gives what it writes.
fn run_release(name: &str, source: &str) -> String {
    let folder = folder(&format!("release_{name}"));
    fs::write(folder.join("a.rob"), source).unwrap();
    let output = rob(&folder, &["build", "--release", "-o", "fast", "a.rob"]);
    assert!(output.status.success(), "{name}: {output:?}");
    let output = Command::new(folder.join("fast")).output().unwrap();
    let errors = String::from_utf8(output.stderr).unwrap();
    format!("{}{errors}", String::from_utf8(output.stdout).unwrap())
}

#[test]
fn release() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/run");
    for name in [
        "values",
        "objects",
        "open_droppable",
        "shared",
        "lambdas_kept",
        "dispatch",
        "append",
        "fast",
        "filled",
        "handles",
        "walks",
        "match_ranges",
        "match_negative",
        "bits",
        "for_underscore",
        "arrays",
        "yields",
        "yields_exits",
        "yields_interfaces",
        "yields_trees",
        "yields_changes",
        "yields_optional",
        "steady_lists",
        "weak",
        "texts_fast",
        "targets",
        "threads",
        "threads_java",
        "parallel",
        "sorting",
        "small_maps",
        "list_parts",
    ] {
        let source = fs::read_to_string(folder.join(format!("{name}.rob"))).unwrap();
        let fast = run_release(name, &source);
        let slow = run(&format!("{name}_twin"), &source);
        assert_eq!(format!("{fast}--- code 0\n"), slow, "{name}");
    }
    // A result that does not fit wraps, but a division by zero still stops the program.
    let source =
        "fun f(a: Int, b: Int): Unit { println(\"${a + b} ${a * b} ${-a} ${a / -b} ${a % -b}\"); }
        fun g(a: Int, b: Int): Unit { println(\"${a / b}\"); }
        fun main(): Unit { f(-2147483648, 1); f(2147483647, 1); g(1, 0); }";
    let expected = "-2147483647 -2147483648 -2147483648 -2147483648 0
-2147483648 2147483647 -2147483647 -2147483647 0
panic in 'g': division by zero
";
    assert_eq!(run_release("numbers", source), expected);
}

/// Follows a program in a debugger. `a_debugger_finds_each_file` uses the one of macOS.
#[cfg(not(target_os = "macos"))]
#[test]
fn debugger() {
    let source = include_str!("debug/steps.rob");
    let folder = folder("debugger");
    fs::write(folder.join("a.rob"), source).unwrap();
    let output = rob(&folder, &["build", "a.rob"]);
    assert!(output.status.success(), "{output:?}");
    let line = |text: &str| {
        let found = source.lines().position(|line| line.contains(text));
        format!("break a.rob:{}", found.unwrap() + 1)
    };
    let first = [
        "set debuginfod enabled off".to_owned(),
        "set width 0".to_owned(),
        line("mut counter:"),
        "run".to_owned(),
    ];
    let steps = std::iter::repeat_n("next".to_owned(), 12);
    let rest = [
        "info locals counter".to_owned(),
        "info locals event".to_owned(),
        "info locals maybe".to_owned(),
        line("y: Int = x * counter"),
        line("total += double"),
        "continue".to_owned(),
        "backtrace 2".to_owned(),
        "print x".to_owned(),
        "print counter.count".to_owned(),
        "continue".to_owned(),
        "info locals".to_owned(),
        "info args".to_owned(),
        "break Counter.add".to_owned(),
        "break largest".to_owned(),
        "continue".to_owned(),
        "finish".to_owned(),
        "ptype counter".to_owned(),
        "delete".to_owned(),
        line("println(\"${half}"),
        "continue".to_owned(),
        "info locals".to_owned(),
        "print counter.count".to_owned(),
        "backtrace 3".to_owned(),
        "kill".to_owned(),
    ];
    let mut command = Command::new("gdb");
    command.args(["-nx", "-q", "-batch"]).current_dir(&folder);
    // The `gdb` of Windows cuts an argument that has a space, and an error stops a whole file.
    for (index, line) in first.into_iter().chain(steps).chain(rest).enumerate() {
        let file = format!("command{index}");
        fs::write(folder.join(&file), line).unwrap();
        command.args(["-x", &file]);
    }
    let output = command
        .arg(format!("./a{EXE_SUFFIX}"))
        .output()
        .expect("this test needs 'gdb'");
    let text = String::from_utf8(output.stdout).unwrap();
    // The addresses and the number of the process change, and the thread library is not everywhere.
    let mut lines = Vec::new();
    let changes = |line: &&str| {
        let words = ["thread", "[New Thread ", "(process "];
        words.iter().any(|word| line.contains(word))
    };
    let text = text.replace("Thread 1 hit ", ""); // Windows adds threads to each program
    for line in text.lines().filter(|line| !changes(line)) {
        let words = line.split(' ').map(|word| match word.starts_with("0x") {
            true => "0x..",
            false => word,
        });
        lines.push(words.collect::<Vec<_>>().join(" "));
    }
    insta::assert_snapshot!(lines.join("\n"));
}

/// Rob and Rust agree on every character.
#[test]
fn characters() {
    let source = "fun show(n: Int): Unit {
            c: Char = n.toChar(); text: String = c.toString();
            low: String = text.toLowerCase(); up: String = text.toUpperCase();
            if (low != text || up != text) {
                println(\"${n} ${low} ${up} ${c.toLowerCase()} ${c.toUpperCase()}\");
            }
            if (c.isLetter() != (n - 1).max(0).min(55295).toChar().isLetter() && n < 55296) {
                println(\"${n} ${c.isLetter()}\");
            }
            if (c.isWhitespace()) { println(\"${n} [${\"${text}.${text}\".trim()}]\"); }
        }
        fun main(): Unit {
            for (n: Int in 0..55296) { show(n); }
            for (n: Int in 57344..1114112) { show(n); }
        }";
    let mut expected = String::new();
    let only = |c: char, all: String| match all.chars().count() {
        1 => all,
        _ => c.to_string(),
    };
    for c in '\0'..=char::MAX {
        let n = u32::from(c);
        let low = c.to_lowercase().to_string();
        let up = c.to_uppercase().to_string();
        if low != c.to_string() || up != c.to_string() {
            let (a, b) = (only(c, low.clone()), only(c, up.clone()));
            writeln!(expected, "{n} {low} {up} {a} {b}").unwrap();
        }
        let before = char::from_u32(n.saturating_sub(1).min(55295)).unwrap();
        if c.is_alphabetic() != before.is_alphabetic() && n < 55296 {
            writeln!(expected, "{n} {}", c.is_alphabetic()).unwrap();
        }
        if c.is_whitespace() {
            writeln!(expected, "{n} [.]").unwrap();
        }
    }
    // Not `assert_eq`, which would write a megabyte.
    let found = run_release("characters", source);
    let differs = found.lines().zip(expected.lines()).find(|(a, b)| a != b);
    assert_eq!(differs, None);
    assert_eq!(found.len(), expected.len());
}

#[test]
fn methods_that_stop_the_program() {
    for (code, message) in [
        ("\"abc\".substring(2, 1)", "this part is not in the text"),
        ("\"abc\".substring(0, 4)", "this part is not in the text"),
        ("\"abc\".substring(-1, 2)", "this part is not in the text"),
        ("\"12a\".toInt()", "this text is not an 'Int'"),
        (
            "\"a\".repeat(-1)",
            "'repeat' needs a number that is not negative",
        ),
        (
            "1.5.format(-1)",
            "'format' needs a number that is not negative",
        ),
        ("small.abs()", "the result is too large"),
        ("xs.get(3)", "there is no element 3 in a list of 3 elements"),
        (
            "xs.get(-1)",
            "there is no element -1 in a list of 3 elements",
        ),
        (
            "xs.set(3, 1)",
            "there is no element 3 in a list of 3 elements",
        ),
        (
            "xs.swap(0, 3)",
            "there is no element 3 in a list of 3 elements",
        ),
        (
            "xs.insert(4, 1)",
            "there is no element 4 in a list of 3 elements",
        ),
        (
            "xs.removeAt(3)",
            "there is no element 3 in a list of 3 elements",
        ),
        (
            "one.removeLast()",
            "there is no element 0 in a list of 0 elements",
        ),
        ("xs.slice(-1, 2)", "this part is not in the list"),
        ("xs.slice(2, 1)", "this part is not in the list"),
        ("xs.slice(2, 4)", "this part is not in the list"),
        ("one.drop(-1)", "'drop' needs a number that is not negative"),
        (
            "List.filled(small, 1).size()",
            "a list needs a size that is not negative",
        ),
        ("xs.sum()", "the result is too large"),
    ] {
        let source = format!(
            "fun main(): Unit {{ small: Int = -2147483648; mut xs: List<Int> = List.of(1, 2147483647, 3);
                mut one: List<Int> = List.of(1); one.clear(); println(\"${{{code}}}\"); }}"
        );
        let expected = format!("--- errors\npanic in 'main': {message}\n--- code 101\n");
        assert_eq!(run("stops", &source), expected, "{code}");
    }
}

#[test]
fn threads_that_stop_the_program() {
    // The other threads do not end, and the message is written once.
    let source = "class Wait { never: Mutex<Bool> = Mutex(false); }
        fun fail(n: Int): Int { return 1 / n; }
        fun main(): Unit {
            wait: shared Wait = shared Wait();
            mut tasks: List<Task<Int>> = List.empty();
            for (i: Int in 0..4) {
                tasks.add(spawn(move () -> { wait.never.getMutWhen((b: Bool) -> b); return 1; }));
            }
            for (i: Int in 0..4) { tasks.add(spawn(move () -> fail(0))); }
            println(\"${tasks.removeAt(0).join()}\");
        }";
    let output = run_release("stopped_threads", source);
    assert_eq!(output, "panic in 'fail': division by zero\n");
    // Nobody else can change the content.
    let source = "fun main(): Unit {
            list: Mutex<List<Int>> = Mutex(List.empty());
            println(\"${list.waitFor(5, (l: List<Int>) -> l.size() > 0)}\");
            list.getMutWhen((l: List<Int>) -> l.size() > 0).clear();
        }";
    let expected = "false\n--- errors\npanic: this 'getMutWhen' waits without end: \
        no other thread can change the content\n--- code 101\n";
    assert_eq!(run("endless", source), expected);
}

#[test]
fn calls_that_are_too_deep() {
    let deep = "fun f(n: Int): Int { return if (n == 0) { 0 } else { 1 + f(n - 1) * 2 % 7 }; }";
    let message = "panic: the calls are too deep: does a function call itself without end?\n";
    for (name, start) in [
        ("deep", "println(\"${f(1000000000)}\");"),
        (
            "deep_task",
            "task: Task<Int> = spawn(() -> f(1000000000)); println(\"${task.join()}\");",
        ),
        (
            "deep_turns",
            "mut out: List<Int> = List.filled(1000, 0);
            parallel for (i: Int in 0..1000) { out.set(i, f(1000000000)); }",
        ),
    ] {
        // What was written before is not lost.
        let source = format!("{deep} fun main(): Unit {{ println(\"before\"); {start} }}");
        let output = run_release(name, &source);
        assert_eq!(output.matches("before\n").count(), 1, "{name}: {output}");
        assert!(output.contains(message), "{name}: {output}");
    }
}

#[test]
fn error_output() {
    let source = "fun main(): Int {
            print(\"a\"); printError(\"é${1}\"); println(\"b\"); printError(\"\");
            task: Task<Unit> = spawn(() -> printError(\"c\")); task.join();
            return 3;
        }";
    assert_eq!(
        run("error_output", source),
        "ab\n--- errors\né1\n\nc\n--- code 3\n"
    );
}

#[test]
fn log_levels() {
    let source = r#"
        AUDIT: LogLevel = LogLevel("AUDIT", 35);
        data class Box(name: String);
        fun eat(move b: Box): String { println("eaten"); return b.name.clone(); }
        fun level(move b: Box): LogLevel { println("level"); return LogLevel(b.name.clone(), 25); }
        fun fails(): String throws IoError { throw IoError("no"); }
        fun main(): Unit {
            n: Int = 8080; a: Box = Box("a"); b: Box = Box("b"); c: Box = Box("c");
            Log.debug(eat(move a));
            Log.info("port ${n}");
            Log.warn("two\nlines");
            Log.error("");
            Log.at(AUDIT, "user ${n}");
            Log.at(message = eat(move b), level = level(move c));
            Log.at(LogLevel("A LONG NAME", -5), "é");
            try { Log.debug(try fails()); println("ignored"); } catch (e: IoError) { println("caught"); }
            task: Task<Unit> = spawn(() -> Log.at(AUDIT, "task")); task.join();
        }"#;
    let folder = build("log_levels", source);
    let (info, warn, error) = ("INFO  port 8080", "WARN  two\n  lines", "ERROR ");
    let (audit, task) = ("AUDIT user 8080", "AUDIT task");
    let all = [
        "DEBUG a",
        info,
        warn,
        error,
        audit,
        "c     b",
        "A LONG NAME é",
        task,
    ];
    let bad = "LOG_LEVEL is 'audit': write debug, info, warn, error or a number";
    for (wanted, lines, output) in [
        (
            "",
            &[info, warn, error, audit, "c     b", task][..],
            "level\neaten\nignored\n",
        ),
        ("WARN", &[warn, error, audit, task], "level\nignored\n"),
        ("35", &[error, audit, task], "level\nignored\n"),
        ("41", &[], "level\nignored\n"),
        (
            "debug",
            &[all[0], info, warn, error, audit, all[5], task],
            "eaten\nlevel\neaten\ncaught\n",
        ),
        ("-5", &all, "eaten\nlevel\neaten\ncaught\n"),
        (
            "audit",
            &[bad, info, warn, error, audit, "c     b", task],
            "level\neaten\nignored\n",
        ),
    ] {
        let mut command = Command::new(folder.join("a"));
        let result = command.env("LOG_LEVEL", wanted).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&result.stdout), output, "{wanted}");
        let mut found = String::new();
        for line in String::from_utf8_lossy(&result.stderr).lines() {
            // `2026-12-27T15:04:07Z `
            let has_date = line.starts_with("20") && line.get(19..21) == Some("Z ");
            writeln!(found, "{}", if has_date { &line[21..] } else { line }).unwrap();
        }
        let expected: String = lines.iter().map(|line| format!("{line}\n")).collect();
        assert_eq!(found, expected, "{wanted}");
    }
}

#[test]
fn exit_codes() {
    let folder = folder("exit_codes");
    for (source, code) in [
        ("fun main(): Int { return 42; }", 42),
        (
            "fun main(): Int { mut x: Int = 1; y: Int = 7; x = y; return x; }",
            7,
        ),
        ("fun main(): Unit { }", 0),
        (
            "fun main(): Unit { a: Double = 1.5; b: Char = 'é'; c: Bool = true; d: Long = 5; }",
            0,
        ),
    ] {
        fs::write(folder.join("a.rob"), source).unwrap();
        let output = rob(&folder, &["build", "a.rob"]);
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{source}");
        assert_eq!(output.status.code(), Some(0), "{source}");
        let status = Command::new(folder.join("a")).status().unwrap();
        assert_eq!(status.code(), Some(code), "{source}");
    }
}

#[test]
fn name_of_the_program() {
    let folder = folder("name_of_the_program");
    let source = "fun main(): Int { return 3; }";
    fs::write(folder.join("a.rob"), source).unwrap();
    fs::write(folder.join("source"), source).unwrap();
    // The second one looks like an option of the linker.
    for name in ["other", "-lm"] {
        let output = rob(&folder, &["build", "-o", name, "a.rob"]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let status = Command::new(folder.join(name)).status().unwrap();
        assert_eq!(status.code(), Some(3));
    }

    // The program must not take the place of its source.
    let output = rob(&folder, &["build", "source"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(fs::read_to_string(folder.join("source")).unwrap(), source);

    let output = rob(&folder, &["build", "-o", "missing/a", "a.rob"]);
    assert_eq!(output.status.code(), Some(2));
    let errors = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(errors.contains("cannot link the program"), "{errors}");
}

#[test]
fn refused_programs() {
    refuse(
        "no_main",
        "fun other(): Unit { }",
        1,
        "a.rob: the program does not start: it has no 'main' function\n",
    );
    refuse(
        "main_params",
        "fun main(n: Int): Unit { }",
        1,
        "a.rob: 'main' cannot have parameters\n",
    );
    refuse(
        "main_result",
        "fun main(): Long { return 1; }",
        1,
        "a.rob: 'main' must return 'Unit' or 'Int'\n",
    );
    refuse(
        "missing_parts",
        "fun main(): Unit { a: Http? = None; }
         fun other(): Int { a: List<Http> = List.empty(); return 1; }",
        2,
        "a.rob: cannot compile the type 'Http' yet, in 'main'\n\
         a.rob: cannot compile the type 'Http' yet, in 'other'\n",
    );
}
