//! E7 — which JavaScript the front end accepts. One snippet per construct,
//! each in an engine of its own; each returns 1 when it runs.
use crate::{R, eval_i64, new_vm};

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").chars().take(110).collect()
}

pub fn e7() -> R {
    let snippets: [(&str, &str); 65] = [
        (
            "var / function",
            "var x = 1; function f() { return x; } f()",
        ),
        ("let / const", "const a = 1; let b = 2; a + b - 2"),
        ("arrow function", "var f = (x) => x + 1; f(1) - 1"),
        ("template literal", "var n = 1; `a${n}` === \"a1\" ? 1 : 0"),
        (
            "for..of",
            "var s = 0; for (var x of [1, 2, 3]) s += x; s - 5",
        ),
        (
            "for..in",
            "var o = { a: 1 }; var s = 0; for (var k in o) s += o[k]; s",
        ),
        ("destructuring", "var [a, b] = [1, 2]; a + b - 2"),
        (
            "spread in an array literal",
            "var a = [1, 2]; var b = [...a, 3]; b[2] - 2",
        ),
        (
            "rest parameters",
            "function f(...xs) { return xs.length; } f(1, 2, 3) - 2",
        ),
        (
            "default parameter",
            "function f(x = 4) { return x; } f() - 3",
        ),
        (
            "shorthand method",
            "var o = { m() { return 5; } }; o.m() - 4",
        ),
        (
            "computed property",
            "var k = \"k\"; var o = { [k]: 6 }; o.k - 5",
        ),
        (
            "class",
            "class A { constructor() { this.v = 7; } get() { return this.v; } } new A().get() - 6",
        ),
        (
            "class extends / super",
            "class A { m() { return 8; } } class B extends A { m() { return super.m(); } } new B().m() - 7",
        ),
        (
            "generator / yield",
            "function* g() { yield 9; } g().next().value - 8",
        ),
        (
            "Map",
            "var m = new Map(); m.set(\"a\", 11); m.get(\"a\") - 10",
        ),
        ("Set", "var s = new Set([12]); s.has(12) ? 1 : 0"),
        ("Promise", "typeof Promise === \"function\" ? 1 : 0"),
        (
            "async / await",
            "async function f() { return 12; } typeof f() === \"object\" ? 1 : 0",
        ),
        (
            "JSON round trip",
            "JSON.parse(JSON.stringify({ a: 13 })).a - 12",
        ),
        ("Object.keys", "Object.keys({ a: 14 }).length"),
        ("Object.assign", "Object.assign({ a: 15 }, {}).a - 14"),
        (
            "Array.prototype.map / reduce",
            "[1, 2, 3].map(function (x) { return x * 2; }).reduce(function (a, b) { return a + b; }, 0) - 11",
        ),
        (
            "Array.prototype.filter",
            "[1, 2, 3].filter(function (x) { return x > 1; }).length - 1",
        ),
        (
            "optional chaining",
            "var o = { a: { b: 15 } }; (o?.a?.b) - 14",
        ),
        ("nullish coalescing", "var o = null; (o ?? 16) - 15"),
        (
            "regular expression literal",
            "var m = /a(\\d)/.exec(\"a17\"); Number(m[1]) - 16",
        ),
        // strings: what the script can do with a piece of text
        ("string + / .length", "var s = \"a\" + \"b\"; s.length - 1"),
        ("String.prototype.indexOf", "\"abcabc\".indexOf(\"c\") - 2"),
        (
            "String.prototype.includes",
            "\"abc\".includes(\"b\") ? 1 : 0",
        ),
        (
            "String.prototype.startsWith",
            "\"abc\".startsWith(\"ab\") ? 1 : 0",
        ),
        (
            "String.prototype.slice",
            "\"abcdef\".slice(1, 3) === \"bc\" ? 1 : 0",
        ),
        (
            "String.prototype.substring",
            "\"abcdef\".substring(1, 3) === \"bc\" ? 1 : 0",
        ),
        (
            "String.prototype.charAt",
            "\"abc\".charAt(1) === \"b\" ? 1 : 0",
        ),
        (
            "String.prototype.toUpperCase",
            "\"aB\".toUpperCase() === \"AB\" ? 1 : 0",
        ),
        ("String.prototype.trim", "\" a \".trim() === \"a\" ? 1 : 0"),
        (
            "String.prototype.split",
            "\"a,b\".split(\",\")[1] === \"b\" ? 1 : 0",
        ),
        (
            "String.prototype.replace",
            "\"aa\".replace(\"a\", \"b\") === \"ba\" ? 1 : 0",
        ),
        (
            "string bracket access",
            "var s = \"abc\"; s[1] === \"b\" ? 1 : 0",
        ),
        (
            "String.prototype.charCodeAt",
            "\"Ab\".charCodeAt(0) === 65 ? 1 : 0",
        ),
        (
            "String.fromCharCode",
            "String.fromCharCode(66) === \"B\" ? 1 : 0",
        ),
        (
            "String.prototype.repeat",
            "\"ab\".repeat(2) === \"abab\" ? 1 : 0",
        ),
        // other built-ins the scripts and the recovery path may lean on
        (
            "Array.prototype.join",
            "[\"a\", \"b\"].join(\"-\") === \"a-b\" ? 1 : 0",
        ),
        ("Array.prototype.indexOf", "[1, 2].indexOf(2)"),
        (
            "Array.prototype.push",
            "var a = [1]; a.push(2); a.length - 1",
        ),
        ("Array.prototype.pop", "[1, 2].pop() - 1"),
        ("Array.prototype.sort", "[3, 1, 2].sort()[0]"),
        ("Array.isArray", "Array.isArray([]) ? 1 : 0"),
        ("parseInt / Number", "parseInt(\"42\") + Number(\"1\") - 42"),
        ("String(x)", "String(5) === \"5\" ? 1 : 0"),
        ("isNaN", "isNaN(Number(\"x\")) ? 1 : 0"),
        (
            "Number.prototype.toFixed",
            "(1.234).toFixed(2) === \"1.23\" ? 1 : 0",
        ),
        ("Math", "Math.floor(1.5) + Math.max(1, 2) - 2"),
        (
            "throw / try..catch / Error",
            "var c = 0; try { throw new Error(\"boom\"); } catch (e) { c = 1; } c",
        ),
        (
            "TypeError.message",
            "var m = \"\"; try { null.x; } catch (e) { m = e.message; } typeof m === \"string\" ? 1 : 0",
        ),
        (
            "typeof / instanceof",
            "typeof [] === \"object\" && [] instanceof Array ? 1 : 0",
        ),
        ("hasOwnProperty", "({ a: 1 }).hasOwnProperty(\"a\") ? 1 : 0"),
        (
            "Object.getPrototypeOf",
            "Object.getPrototypeOf({}) === Object.prototype ? 1 : 0",
        ),
        (
            "Function.prototype.call / apply",
            "function f(a, b) { return a + b; } f.call(null, 1, 1) + f.apply(null, [1, 1]) - 3",
        ),
        (
            "closure over var",
            "(function () { var n = 0; return function () { n += 1; return n; }; })()()",
        ),
        ("Date", "typeof Date === \"function\" ? 1 : 0"),
        (
            "console.log",
            "typeof console === \"object\" && typeof console.log === \"function\" ? 1 : 0",
        ),
        (
            "print (engine builtin)",
            "typeof print === \"function\" ? 1 : 0",
        ),
        // a function installed under a keyword's name
        (
            "globalThis.delete(..) as a property",
            "globalThis.delete = function () { return 7; }; globalThis.delete() - 6",
        ),
        (
            "delete(..) is the operator, not a call",
            "globalThis.delete = function (x) { globalThis.reached = 7; return 7; }; var r = delete('a'); typeof r === \"boolean\" && globalThis.reached === undefined ? 1 : 0",
        ),
    ];
    let mut ok = 0;
    let mut missing = Vec::new();
    for (what, src) in snippets {
        // a fresh engine per snippet: a top-level `const`, `let` or `class`
        // of one snippet would otherwise clash with the next one's names
        let vm = new_vm();
        let mut t = vm.attach();
        match eval_i64(&mut t, src) {
            Ok(1) => ok += 1,
            Ok(other) => missing.push(format!("{what}: ran, but returned {other}")),
            Err(e) => missing.push(format!("{what}: {}", first_line(&e))),
        }
    }
    println!("[E7] {ok} of {} constructs accepted", snippets.len());
    for m in &missing {
        println!("[E7]   not accepted - {m}");
    }
    Ok(())
}
