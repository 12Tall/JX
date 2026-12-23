"""Build and verify three JX compiler generations, without modifying the seed."""
import argparse
import errno
import hashlib
import json
import os
from pathlib import Path
import resource
import runpy
import shutil
import signal
import subprocess
from tempfile import TemporaryDirectory
import time

ROOT = Path(__file__).resolve().parents[1]
DRIVER = "compiler/compile.jx"
MAX_TRANSPORT = 16 << 20
MAX_IMAGE_BYTES = (MAX_TRANSPORT - len(b"JXE1\n\n")) // 2
SAMPLES = ("answer", "scalar", "scalar_loop", "scalar_bits", "recursion",
           "control_flow", "loop", "tail", "inference", "operators", "ordering", "lexer", "json",
           "iteration", "modules/unpack", "bench/routes", "methods", "bench/inventory", "modules/users",
           "inheritance", "bench/tariffs", "interfaces", "bench/meters", "cleanup", "bench/cleanup",
           "composition", "bench/fleet", "closures", "generic_stack", "collections", "vector", "read_text",
           "resources", "ownership", "handoff", "workers", "parallel", "kernels", "deadline",
           "bench/workers", "bench/parallel", "bench/kernels", "bench/deadline",
           "audit", "waits", "read_scan", "mixed_ranges", "runtime", "write_map",
           "bench/audit", "bench/waits")
UNICODE = r'''import {isAlphabetic, isAlphanumeric, isWhitespace, quoteChar} from "std.unicode"
for s in ["", "a", "文π𐐀", "字２", "ᛮ", "a1", " ", "\r\n\t　", "字 ", "🙂"] {
    print(isAlphabetic(s), isAlphanumeric(s), isWhitespace(s))
}
for ch in "a'\"\\\n\r\t甲🙂́　" {
    const q = quoteChar(ch)
    print(q, q.length)
}
print(0x00000000, 0x7fffffff, 0x80000000, 0xffff_ffff, 0o37777777777)
print(0b11111111111111111111111111111111, 0x5f5e100, 0x10000000)
'''
SERVICES = r'''import {argCount, arg, setExitCode} from "std.process"
import {readText, writeTextNew} from "std.fs"
import {readStdin, writeStdout, writeStderr} from "std.io"
const path, missing = arg(0)
if missing != null { print(missing); setExitCode(1) }
else {
    const _, bad = arg(-1)
    const _, past = arg(argCount())
    print(argCount(), bad, past)
    const data, inputError = readStdin(7)
    if inputError != null { print(inputError) }
    else {
        const count, error = writeTextNew(path, data)
        if error != null { print(error) }
        else { print(count) }
    }
    const text, failed = readText(path, 7)
    if failed != null { print(failed) }
    else {
        const n, err = writeStdout(text)
        if err != null { print(err) }
        else { print(n, text.length) }
    }
    const _, limit = readText(path, -1)
    const _, small = readText(path, 6)
    const _, invalid = readText("", 10)
    const _, badText = readText("bad-utf8", 4)
    const _, collision = writeTextNew(path, "changed")
    print(limit, small, invalid, badText, collision)
    const _, e = writeStderr("stderr\n")
    if e != null { print(e) }
    setExitCode(37)
}
'''

# Fixed VM results let a pre-exception release seed bootstrap the compiler
# without having to parse try/catch or provide the new math entry points.
MATH = '''import {min as least,max,isEven,isOdd,abs as absolute,clamp as bound} from "std.math"
import {isNaN,isFinite,isInfinite,isNormal,isSubnormal,isNegativeZero as neg} from "std.math"
import {floor,ceil,trunc,round,sqrt} from "std.math"
import {sin as sine,cos,tan,asin,acos,atan,atan2 as direction} from "std.math"
import {exp,exp2,expm1,log,log2,log10,log1p,ln} from "std.math"
fn min(a:i32,b:i32):i32 => a+b
fn mark(x:i32):i32 {print("arg",x);return x}
fn classify(x:f64) {
    print(isFinite(x),isNormal(x),isSubnormal(x),isInfinite(x),isNaN(x),neg(x))
}
fn delayed() {
    let x:i64=-9223372036854775808
    errdefer print("cleanup")
    defer absolute(x)
    x=3
}
print(min(2,3),least(2,3),max(-5,-7),isEven(-2147483648),isOdd(-3),isOdd(0))
print(bound(mark(7),mark(-1),mark(3)))
print(direction(mark(0),mark(-1)))
print(true ? absolute(mark(-8)) : absolute(-2147483648))
print(least(-9223372036854775808,0),max(0,9223372036854775807),absolute(i64(-2147483648)))
print(bound(1,i64(0),5)<<32,bound(2,0,i64(3))<<32,least(1,i64(2))<<32)
print(bound(-9,0,2),bound(8,3,3),bound(2,0,0.25),absolute(-0.5))
const nan=0.0/0.0
const inf=1.0/0.0
print(isNaN(least(nan,1)),isNaN(max(2,nan)),isNaN(bound(nan,-1,1)),bound(inf,-1,2))
print(neg(least(0,-0.0)),neg(least(-0.0,0)),neg(max(-0.0,0)),neg(max(0,-0.0)))
print(neg(sqrt(-0.0)),neg(absolute(-0.0)),neg(bound(-0.0,0.0,1)),neg(bound(0.0,-1,-0.0)))
classify(-0.0)
classify(-5e-324)
classify(2.2250738585072014e-308)
classify(-inf)
classify(nan)
print(floor(-2.1),ceil(-2.1),trunc(-2.1),round(-2.5),round(1.5),round(2.5))
print(round(0.49999999999999994),round(0.5000000000000001),round(4503599627370495.5))
print(neg(ceil(-0.5)),neg(round(-0.5)),neg(trunc(-5e-324)),neg(floor(-0.0)))
print(sqrt(2),isNaN(sqrt(-1)),sqrt(inf),round(bound(sqrt(25)/8,0,1)*100))
print(sine(0.5),cos(0.5),tan(0.5),asin(0.5))
print(acos(0.5),atan(0.5),direction(0.5,0.25))
print(exp(0.5),exp2(0.5),expm1(0.5),log(0.5))
print(log2(0.5),log10(0.5),log1p(0.5),ln(0.5))
const angle=direction(1,0)
print(angle,sine(angle),cos(0),tan(0),asin(1),acos(1),atan(0))
print(exp(0),exp2(10),expm1(log1p(1e-20)),log(1),log2(1024),log10(1000),ln(f64(i64(1))))
print(neg(sine(-0.0)),neg(direction(-0.0,1)),neg(expm1(-0.0)),neg(log1p(-0.0)))
print(isNaN(sine(inf)),isNaN(asin(2)),isNaN(log(-1)),isInfinite(exp(1000)))
try {print(absolute(-2147483648))} catch(e) {print(e)}
try {delayed()} catch(e) {print(e)}
try {print(bound(0,4,3))} catch(e) {print(e)}
try {print(bound(0,4294967296,1))} catch(e) {print(e)}
try {print(bound(0,nan,1))} catch(e) {print(e)}
try {print(bound(0,1,nan))} catch(e) {print(e)}
try {print(least(i64(2),0.5))} catch(e) {print(e)}
try {print(bound(2.0,0,i64(3)))} catch(e) {print(e)}
try {print(sqrt(i64(4)))} catch(e) {print(e)}
try {print(direction(0,i64(4)))} catch(e) {print(e)}
const bad = JSON.parse('{"x":false}')
try {print(absolute(bad.x))} catch(e) {print(e)}
try {print(least(0,bad.x))} catch(e) {print(e)}
try {print(isEven(bad.x))} catch(e) {print(e)}
try {print(sqrt(bad.x))} catch(e) {print(e)}
try {print(bound(2,bad.x,3))} catch(e) {print(e)}
try {print(direction(0,bad.x))} catch(e) {print(e)}
print("done")
'''
MATH_OUTPUT = b'''5 2 -5 true true false
arg 7
arg -1
arg 3
3
arg 0
arg -1
3.141592653589793
arg -8
8
-9223372036854775808 9223372036854775807 2147483648
4294967296 8589934592 4294967296
0 3 0.25 0.5
true true true 2
true true false false
true false true false
true false false false false true
true false true false false false
true true false false false false
false false false true false false
false false false false true false
-3 -2 -2 -2 2 2
0 1 4503599627370496
true true true true
1.4142135623730951 true Infinity 62
0.479425538604203 0.8775825618903728 0.5463024898437905 0.5235987755982989
1.0471975511965979 0.4636476090008061 1.1071487177940904
1.6487212707001282 1.4142135623730951 0.6487212707001282 -0.6931471805599453
-1 -0.3010299956639812 0.4054651081081644 -0.6931471805599453
1.5707963267948966 1 1 0 1.5707963267948966 0 0
1 1024 0.00000000000000000001 0 10 3 0
true true true true
true true true true
i32 overflow
cleanup
i64 overflow
invalid clamp bounds
invalid clamp bounds
invalid clamp bounds
invalid clamp bounds
i64 and f64 require an explicit conversion
i64 and f64 require an explicit conversion
i64 and f64 require an explicit conversion
i64 and f64 require an explicit conversion
abs expects a number
min expects two numbers
isEven expects an i32
sqrt expects an f64 or i32
clamp expects three numbers
atan2 expects two f64 or i32 arguments
done
'''

LOCAL_BYTES = 'export fn isValidUtf8(bytes:i32[]):bool => false\n'
BYTES = '''import {find as locate} from "std.string"
import {isValidUtf8 as valid,readU16BE as be16,readU16LE,toU16BE,toU16LE} from "std.bytes"
import {readU32BE,readU32LE as le32,toU32BE,toU32LE} from "std.bytes"
import {isValidUtf8 as local} from "./std.bytes.jx"
fn mark(n:i32):i32 {print("mark",n);return n}
print(local([0]),valid([0]),valid([]))
const text="中🙂乙🙂乙"
print(locate(text,"乙🙂"),locate(text,"丙"),locate(text,""),locate("",""),locate("abababac","ababac"))
print(locate(needle:"🙂",text:"1🙂2"))
const badNeedle = JSON.parse('{"key":0}')
try {print(locate(text,badNeedle.key))} catch(e) {print(e)}
print(valid([0,127,194,128,223,191,224,160,128,237,159,191,238,128,128,239,191,191]))
print(valid([240,144,128,128,244,143,191,191]),valid([244,144,128,128]),valid([245,128,128,128]))
print(valid([128]),valid([192,128]),valid([224,159,191]),valid([237,160,128]),valid([240,143,191,191]))
print(valid([194]),valid([228,184]),valid([240,144,128]),valid([240,144,88,128]))
print(valid([-1]),valid([256]),valid([194,384]))
const frame:i32[]=[0,137,171,205,239]
print(be16(frame,1),readU16LE(frame,3),readU32BE(frame,1),le32(frame,1),frame)
print(toU16BE(35243),toU16LE(35243),toU32BE(2309737967),toU32LE(2309737967))
print(be16(toU16BE(0),0),readU16LE(toU16LE(65535),0))
print(readU32BE(toU32BE(4294967295),0),le32(toU32LE(2147483648),0))
print(u8(-0.0),u16(65535.0),u32(4294967295.0),u8(u32(255)),u16(i64(65535)))
print(u8(1)<<31,u16(1)<<31,u32(1)<<32,u32(4294967295)+1)
print(true ? u8(mark(42)) : u8(mark(-1)))
try {print(u8(mark(256)))} catch(e) {print(e)}
try {print(u8(4294967297))} catch(e) {print(e)}
try {print(u8(0.5))} catch(e) {print(e)}
try {print(u16(-1))} catch(e) {print(e)}
try {print(u16(1.0/0.0))} catch(e) {print(e)}
try {print(u32(0.0/0.0))} catch(e) {print(e)}
try {print(u32(4294967296.0))} catch(e) {print(e)}
try {print(toU16BE(65536))} catch(e) {print(e)}
try {print(toU32LE(4294967296))} catch(e) {print(e)}
try {print(be16([0,256],0))} catch(e) {print(e)}
try {print(le32([0,0,0,-1],0))} catch(e) {print(e)}
try {print(readU16LE(frame,-1))} catch(e) {print(e)}
try {print(readU32BE(frame,2))} catch(e) {print(e)}
'''
BYTES_OUTPUT = b'''false true true
2 -1 0 0 2
1
expected string
true
true false false
false false false false false
false false false false
false false false
35243 61389 2309737967 4023233417 [0, 137, 171, 205, 239]
[137, 171] [171, 137] [137, 171, 205, 239] [239, 205, 171, 137]
0 65535
4294967295 2147483648
0 65535 4294967295 255 65535
-2147483648 -2147483648 4294967296 4294967296
mark 42
42
mark 256
expected an in-range u8 integer
expected an in-range u8 integer
expected an in-range u8 integer
expected an in-range u16 integer
expected an in-range u16 integer
expected an in-range u32 integer
expected an in-range u32 integer
expected an in-range u16 integer
expected an in-range u32 integer
expected an in-range u8 integer
expected an in-range u8 integer
index out of bounds
index out of bounds
'''

# The old seed does not need to parse the exception handlers below.
REGEX = r'''import {compile as pattern,test as matches,find as first,findAll,replace,replaceAll as sub} from "std.regex"
import {find as locate,replaceAll as literal} from "std.string"
const re=pattern("(a)?(😀+)")
const alias=re
print(re,re==alias,re==pattern("(a)?(😀+)"))
const text="中😀a😀😀"
const hits=findAll(alias,text)
print(hits.length,hits[0].start,hits[0].end,hits[0].groups,hits[0].spans)
print(hits[1].text,hits[1].groups,hits[1].spans)
hits[0].groups[2]="edit"
hits[0].spans[2][1]=9
const again=first(re,"😀")
print(again.groups[2],again.spans[2],first(re,"aa")==null,matches(alias,"😀"))
print(locate(text,"a"),literal("a.b",".","-"),sub(".","a.b","-"))
print(first("(ab|a)+b","aab").groups,first("a|ab","ab").text,first("a+?","aaa").text)
print(first("(a)()","a").spans[2],findAll("","").length,findAll("a*","aab").length)
print(sub("","甲😀","|"),sub("^|$","甲😀","|"),sub("a*","aab","#"))
print(sub("([A-Z])(\\d)?","R Q9","$$($&,$0,$1,$2)"))
print(replace(re,text,"<$2>"),sub(alias,text,"<$2>"),sub("x",text,"-"))
print(matches("^.$","🚆"),matches("^\\d+$","４２"),matches("^[^0-9\\s]+$","猫　"))
try {pattern("😀)")} catch(e) {print(e)}
try {first("[x","")} catch(e) {print(e)}
try {replace("z","a","$1")} catch(e) {print(e)}
try {sub("z","a","$")} catch(e) {print(e)}
try {pattern("a{1001}")} catch(e) {print(e)}
let repeated="a"
for i in 0..12 {repeated+=repeated}
try {findAll("",repeated)} catch(e) {print(e)}
print(matches(re,"a😀"),first(re,text).text)
'''
REGEX_OUTPUT = '''<regex> true false
2 1 2 [😀, null, 😀] [[1, 2], null, [1, 2]]
a😀😀 [a😀😀, a, 😀😀] [[2, 5], [2, 3], [3, 5]]
😀 [0, 1] true true
2 a-b ---
[aab, a] a a
[1, 1] 1 3
|甲|😀| |甲😀| ##b#
$(R,R,R,) $(Q9,Q9,Q,9)
中<😀>a😀😀 中<😀><😀😀> 中😀a😀😀
true false false
invalid regex at scalar 1: unmatched ')'
invalid regex at scalar 2: unclosed character class
invalid regex replacement group
invalid regex replacement, use $$ for a literal dollar
invalid regex at scalar 5: repeat count exceeds 1000
regex match count exceeds 4096
true 😀
'''.encode()

NUMERIC = '''import {sum as total,dot,mean,variance,stddev,matmul as product,solve,fft,ifft,interpolate,trapezoid} from "std.numeric"
fn near(x:f64,y:f64):bool {
    const d=x-y
    return d<5e-12 ? d> -5e-12 : false
}
const big=[1e16,1,-1e16]
print(total(big),dot(big,[1,1,1]),total([]),dot([],[]))
const values=[2,4,4,4,5,5,7,9]
print(mean(values),variance(values,0),stddev(values,0),variance([1,2,3],1))
print(variance([1e16,10000000000000002.0],0),variance([1e16,10000000000000002.0],1))
print(mean([1e308,1e308])==1e308,stddev([1e308,-1e308],0)==1e308,stddev([1e-300,-1e-300],0)==1e-300)
print(product([1,2,3,4,5,6],[7,8,9,10,11,12],2,3,2))
const a:i32[]=[0,1,1,2]
const alias=a
const rhs=[2,5]
const x=solve(a,rhs)
const c=product(a,alias,2,2,2)
print(x,c,product(alias,x,2,2,1))
c[0]=42
x[1]=9
print(a,alias,rhs)
const z=fft([0,1,0,0],[0,0,0,0])
print(z.real,z.imag,ifft(z.real,z.imag).real)
for n in [3,31,97] {
    const real:f64[]=[]
    const imag:f64[]=[]
    for i in 0..n {real.push(i==1 ? 1 : 0);imag.push(i==1 ? 2 : 0)}
    const f=fft(real,imag)
    const y=ifft(f.real,f.imag)
    const power=near(dot(y.real,y.real),1)
    print(f.real.length,f.imag.length,near(y.real[1],1),near(y.imag[1],2),power,near(dot(y.imag,y.imag),4))
    f.real[0]=42
    print(real[1],imag[1],near(f.imag[0],2),near(y.real[1],1))
}
const grid=[-1,0,2,5]
const data=[-1,1,5,11]
print(trapezoid(grid,data),interpolate(grid,data,-1),interpolate(grid,data,5),interpolate(grid,data,0.5))
print(interpolate([-1e308,1e308],[-1e308,1e308],0),trapezoid([0,1],[1e308,1e308])==1e308)
try {mean([])} catch(e) {print(e)}
try {dot([1],[])} catch(e) {print(e)}
try {variance([1],1)} catch(e) {print(e)}
try {total([i64(2)])} catch(e) {print(e)}
try {mean([0.0/0.0])} catch(e) {print(e)}
try {total([1e308,1e308])} catch(e) {print(e)}
try {product([1],[1],2,1,1)} catch(e) {print(e)}
try {solve([1,2,2,4],[3,6])} catch(e) {print(e)}
try {fft([],[])} catch(e) {print(e)}
try {ifft([0],[0,1])} catch(e) {print(e)}
try {interpolate([1,2],[4,5],3)} catch(e) {print(e)}
try {trapezoid([2,1],[0,1])} catch(e) {print(e)}
print(total([f64(i64(5))]))
'''
NUMERIC_OUTPUT = b'''1 1 0 0
5 4 2 1
1 2
true true true
[58, 64, 139, 154]
[1, 2] [1, 2, 2, 5] [2, 5]
[0, 1, 1, 2] [0, 1, 1, 2] [2, 5]
[1, 0, -1, 0] [0, -1, 0, 1] [0, 1, 0, 0]
3 3 true true true true
1 2 true true
31 31 true true true true
1 2 true true
97 97 true true true true
1 2 true true
30 -1 11 2
0 true
mean: expected a nonempty sample
dot: expected equal array lengths
variance: expected 0 <= ddof < sample length
sum: i64 requires explicit f64 conversion
mean: expected finite f64 or i32 values
sum: non-finite numeric result
matmul: matrix dimensions do not match array lengths
solve: singular matrix
fft: expected equal real and imaginary lengths in 1..65536
ifft: expected equal real and imaginary lengths in 1..65536
interpolate: interpolation point outside the grid
trapezoid: expected equal lengths >= 2 and strictly increasing x
5
'''

REGEX_NUMERIC_CASES = [
    # Exercise opaque regex handles in the presence of boxed numbers, deep
    # comparison and recursive JSON output, including a caught failure.
    ("mixed-library", '''import {compile,test,find} from "std.regex"
import {sum} from "std.numeric"
import {deepEqual} from "std.compare"
fn again(p) { return p }
const p=compile("😀")
const q=again(p)
print(q,q==p,q==compile("😀"),deepEqual([p],[q]),deepEqual(p,compile("😀")))
print(sum(find(q,"甲😀").spans[0]),test(q,"😀"))
try {print(JSON.stringify([p]))} catch(e) {print(e)}
print(JSON.stringify([sum([1,2])]),test(q,"😀"))
''', b"<regex> true false true false\n3 true\nJSON.stringify unsupported value\n[3.0] true\n"),
    ("regex-contract", REGEX, REGEX_OUTPUT),
    ("numeric-contract", NUMERIC, NUMERIC_OUTPUT),
    ("regex", (ROOT / "examples/regex.jx").read_text(),
     "4 9 JX-42\nJX 42 [7, 9]\ntrue 2\n发车🚆 JX#42 和 RX#7\n".encode()),
    ("numeric", (ROOT / "examples/numeric.jx").read_text(),
     b"2 1 20\n[1, 2] [2, 5]\n[8, 0, -4, 0] [0, 0, 0, 0]\n[1, 3, 1, 3]\n3 7\n"),
]

# Keep padding inside a frame so every terminal cell is checked, including
# the spaces on the right edge of charts and rotated geometry.
TUI = '''import {panel as frame, beside as pair, menu as pick, gauge as meter, chart as graph, wireframe as mesh} from "std.tui"
const names=["A\\nB\x1b[2J", "启🙂动", "e\u0301\\tZ"]
print(frame("热",pick(names,1,10),12,5,true))
print(frame("ok","x中y",4,3,false))
print(frame("",pair("a\\n中","x",1),6,4,false))
print(meter(0,8),meter(0.5,10),meter(1,8))
const data=[-2,0.0,2]
print(frame("plot",pair(graph(data,"line",5,3),graph(data,"bar",6,3),1),14,5,true))
const xyz=[-1,0.0,0,1,0,0,0,1,1.0]
const edges=[0,1,1,2,2,0]
const front=mesh(xyz,edges,0,0,9,5)
const tilted=mesh(xyz,edges,1.1,0.5,9,5)
print(frame("3D",pair(front,tilted,1),21,7,false))
print(data,xyz,edges)
try {frame("a","b",4,-1,true)} catch(e) {print(e)}
try {pair("x","y",239)} catch(e) {print(e)}
try {pick(["a"],1,8)} catch(e) {print(e)}
try {meter(1.01,12)} catch(e) {print(e)}
try {graph([1],"pie",5,3)} catch(e) {print(e)}
try {graph([0.0/0.0],"line",5,3)} catch(e) {print(e)}
try {mesh(xyz,[0,3],0,0,9,5)} catch(e) {print(e)}
try {mesh([0,0,0],[0,0],0,0,9,5)} catch(e) {print(e)}
print(meter(0.5,11))
'''
TUI_OUTPUT = '''+ 热 ======+
|  A B [2J |
|> 启🙂动  |
|  e Z     |
+==========+
+ o+
|x |
+--+
+  --+
|a  x|
|中  |
+----+
[-]   0% [##-]  50% [#] 100%
+ plot ======+
|    *     # |
|--**- #---#-|
|**    #     |
+============+
+ 3D ---------------+
|                   |
|    o          #o  |
|  ++ ++      #o.   |
| o.....o   o#      |
|                   |
+-------------------+
[-2, 0, 2] [-1, 0, 0, 1, 0, 0, 0, 1, 1] [0, 1, 1, 2, 2, 0]
panel: invalid size or index
beside: layout exceeds 240x100 cells
menu: invalid size or index
gauge: expected ratio in 0..1
chart: expected line or bar
chart: expected finite i32 or f64
wireframe: edge index outside model
wireframe: model has no extent
[##--]  50%
'''.encode()

TUI_REDIRECTED = '''import {terminalInfo as info,openScreen as open,closeScreen as close,drawFrame as draw,drawStyled as styled,readEvent as read} from "std.tui"
const t=info()
print(t.interactive,t.cols,t.rows,t.color)
print(open(true),open(false),close(),close())
try {draw("plain")} catch(e) {print(e)}
try {styled("x",[17])} catch(e) {print(e)}
try {read(60001)} catch(e) {print(e)}
try {read(0)} catch(e) {print(e)}
print(close(),info().interactive)
'''
TUI_REDIRECTED_OUTPUT = b'''false 80 24 false
false false false false
drawFrame: screen is not open
drawStyled: expected row color in 0..16
readEvent: timeout must be 0..60000 ms
readEvent: screen is not open
false false
'''

TIME_RANDOM = '''import {formatUtc as utc} from "std.time"
import {RandomV1 as Stream} from "std.random"
print(utc(-62135596800001)=="",utc(253402300800000)=="")
print(utc(-62135596800000),utc(253402300799999))
print(utc(-2203891200001),utc(-2203891200000))
print(utc(-1),utc(0),utc(1))
print(utc(951782400000),utc(978307199999),utc(978307200000))
print(utc(1709210096789),utc(4107542399999),utc(4107542400000),utc(13574563200000))
const a=Stream(0)
const b=Stream(1)
const c=Stream(-1)
for i in 0..6 {print(a.nextI32(),b.nextI32(),c.nextI32())}
print(a.nextF64(),a.nextI32())
const replay=Stream(0)
for i in 0..6 {replay.nextI32()}
print(replay.nextF64(),replay.nextI32())
'''
TIME_RANDOM_OUTPUT = b'''true true
0001-01-01T00:00:00.000Z 9999-12-31T23:59:59.999Z
1900-02-28T23:59:59.999Z 1900-03-01T00:00:00.000Z
1969-12-31T23:59:59.999Z 1970-01-01T00:00:00.000Z 1970-01-01T00:00:00.001Z
2000-02-29T00:00:00.000Z 2000-12-31T23:59:59.999Z 2001-01-01T00:00:00.000Z
2024-02-29T12:34:56.789Z 2100-02-28T23:59:59.999Z 2100-03-01T00:00:00.000Z 2400-02-29T00:00:00.000Z
-638953872 -638953871 638957168
504890837 504890836 -504890838
-1873192400 -1873192399 1873197616
-1873196997 -1873199053 1873195068
462149014 462149015 -460640882
-983347809 -983349865 979611039
0.623795023187995 -973890428
0.623795023187995 -973890428
'''

CLOCKS = '''import {unixMillis as now,monotonicNanos as tick} from "std.time"
import {secureI32 as sample} from "std.random"
const wall=now()
const start=tick()
let last=start
for i in 0..16 {
    const value:i32=sample()
    if (value^value)!=0 {print("invalid")}
    const next=tick()
    if next<last {print("backwards")}
    last=next
}
print(wall,start,last)
'''

DEEP = '''import {deepEqual as same} from "std.compare"
import {buffer,borrowRead} from "std.resource"
class Rank(n:i32) {equals(other:Rank):bool {print("unexpected");return false}}
class Other(n:i32)
struct Link {n:i32,kids:Link[]}
fn grow(leaf:Link):Link {
    let node=leaf
    for i in 0..40 {node=Link{n:i,kids:[node,node]}}
    return node
}
fn mark(x:i32):Rank {print("arg",x);return Rank(7)}
print(same(mark(1),mark(2)),same(Rank(1),Other(1)),same(Rank(1),{n:1}))
print(same(1,1.0),same(-0.0,0),same(i64(-1),-1),same(i64(1),1.0),same(1,true),same("1",1))
print(same([1,2],[2,1]),same(null,null),same(1/0,1/0),same(0/0,0/0))
const nan=[0/0]
print(same(nan,nan))
const shared={x:1,y:"京都"}
const a={rows:[shared,shared],ok:true}
const b={ok:true,rows:[{y:"京"+"都",x:1},{x:1,y:"京都"}]}
print(same(a,b),same(b,a),same(a.rows,b.rows))
b.rows[1].x=2
print(same(a,b),same(b,a),same(a,a))
const doc=JSON.parse('{"a":null,"row":[1,2]}')
const key="读"+"数"
doc[key]=JSON.parse('{"b":2,"c":[false,"京都",null]}')
const obj={读数:{c:[false,"京都",null],b:2},row:[1,2],a:null}
print(same(doc,obj),same(obj,doc),same(doc[key],JSON.parse('{"d":[false,"京都",null],"b":2}')))
print(same({x:null},{}),same({x:null},{y:null}),same({x:null},{x:null}))
const left=Link{n:1,kids:[]}
const right=Link{n:1,kids:[]}
const l=grow(left)
const r=grow(right)
print(same(l,r),l.kids[0]==l.kids[1])
right.n=2
print(same(l,r),same(r,l),r.kids[0]==r.kids[1])
// Resource handles compare by identity, without walking a large buffer.
const p1=buffer(1)
const p2=buffer(1)
const big=buffer(70000)
const r1=borrowRead(big)
const r2=borrowRead(big)
print(same(p1,p2),same(p1,p1),same([r1],[r1]),same(r1,r2),same(big,big))
'''
DEEP_OUTPUT = b'''arg 1
arg 2
true false false
true true true false false false
false true true false
false
true true true
false false true
true true false
false false true
true true
false false true
false true true false true
'''

DEEP_LIMIT = '''import {deepEqual as same} from "std.compare"
const a:i32[]=[]
const b:i32[]=[]
for i in 0..65535 {a.push(i);b.push(i)}
print(same(a,b))
a.push(7)
print(same(a,b))
b.push(7)
b[0]=1
print(same(a,b))
b[0]=0
try {
    errdefer print("cleanup")
    print(same(a,b))
} catch(e) {print(e)}
print(a.length,b.length,same([1],[1]))
'''
DEEP_LIMIT_OUTPUT = b'''true
false
false
cleanup
deep comparison limit exceeded
65536 65536 true
'''

PLATFORM = '''import {joinPath as join} from "std.path"
import {makeDir as create, removeDir as remove, readDir as list} from "std.fs"
import {currentDir as cwd, getEnv as lookup, processId as pid, runProcess as launch} from "std.os"
import {fromCode} from "std.ascii"
fn path(base:string,part:string):string {
    const s,err=join(base,part)
    if err!=null {return err}
    return s.length>100 ? String(s.length) : s
}
fn names(dir:string,n:i32):string {
    const s,err=list(dir,n)
    return err==null ? s : err
}
fn env(name:string):string {
    const s,err=lookup(name)
    return err==null ? "["+s+"]" : err
}
fn run(file:string,args:string[]):i32 {
    const code,err=launch(file,args)
    if err==null {return code}
    print(err)
    return -1
}
print(pid(),pid())
const here,ce=cwd()
if ce==null {print(here)}
const nul=fromCode(0)
let pad="x"
for i in 0..12 {pad+=pad}
print(path("目录//","../甲"),path("/","a"),path("a","/b"),path("a",nul))
print(path(pad.slice(0,4091),"甲"),path(pad.slice(0,4092),"甲"))
const dir,de=create("新")
if de==null {print(dir,names(dir,0).length)}
const _,duplicate=create("新")
const _,missing=create("none/sub")
const _,full=remove("full")
const old,re=remove("新")
if re==null {print(old,duplicate,missing,full)}
const _,gone=remove("新")
const items=names("full",5)
print(gone,items=="甲"+nul+"x" ? true : items=="x"+nul+"甲",names("full",4))
print(names("bad",1),names("bad",0),names("",-1),names("",1),names("full",16777217))
print(env("JX_TEST"),env("JX_EMPTY"),env("JX_BAD"),env("JX_MISSING"))
print(env(""),env("a=b"),env(nul),env(pad))
print(run("/bin/true",[]),run("/bin/false",[]),run("/usr/bin/printenv",["JX_TEST"]))
run("/bin/echo",["甲 乙","*"])
run("true",[])
run("./missing",[])
run("/bin/true",[nul])
try {const _,err=launch("/bin/true",[1]);print(err)} catch(e) {print(e)}
const args:string[]=[]
for i in 0..128 {args.push("")}
print(run("/bin/true",args))
args.push("")
run("/bin/true",args)
for i in 0..4 {pad+=pad}
print(run("/bin/true",[pad.slice(1,65536)]))
run("/bin/true",[pad])
'''

CLEANUP_LIB = '''defer print("module")
fn next():i32 { print("default"); return 3 }
export fn show(n:i32, extra:i32=next()) { print("show",n,extra) }
export fn clean(n:i32):i32 {
    defer print("done",n)
    errdefer print("failed",n)
    return 1%n
}
'''
BORROW_BOUNDS = '''fn unused(a:i32[],i:i32) {
    const p=&a[i]
    print("element",i)
}
fn span(a:i32[],lo:i32,hi:i32) {
    const p=&a[lo..hi]
    print("span",lo,hi)
}
fn update(a:i32[],i:i32) {
    const p=&a[1..3]
    raw p[i]+=10
    print("updated",i,p.length,raw p[i])
}
fn mark(i:i32):i32 {print("mark",i);return i}
const a:i32[]=[10,20,30,40]
for i in [-1,3,4] {
    try {unused(a,i)} catch(e) {print("element",i,e)}
}
try {span(a,-1,1)} catch(e) {print("negative",e)}
try {span(a,3,2)} catch(e) {print("reversed",e)}
try {span(a,2,5)} catch(e) {print("past",e)}
try {span(a,5,5)} catch(e) {print("outside",e)}
span(a,4,4)
{
    const empty=&a[2..2]
    print("empty",empty.length)
    try {print(raw empty[0])} catch(e) {print("empty",e)}
}
try {
    const p=&a[mark(1)..mark(3)]
    print("read",raw p[-1])
} catch(e) {print("read",e)}
for i in [-1,0,1,2] {
    try {update(a,i)} catch(e) {print("updated",i,e)}
}
print(a)
try {
    try {
        const p=&a[1..3]
        errdefer print("cleanup")
        raw p[p.length]=99
    } catch(e) {print("inner",e);throw e}
} catch(e) {print("outer",e,a)}
{
    const q=&a[2]
    raw q[0]++
    print(raw q[0])
}
print(a)
try {const p=&a[1..3];raw p[2147483647]++} catch(e) {print("maximum",e)}
try {const p=&a[1..3];print(raw p[true])} catch(e) {print("boolean",e)}
print(a)
'''
BORROW_BOUNDS_OUTPUT = b'''element -1 index out of bounds
element 3
element 4 index out of bounds
negative borrow range out of bounds: expected 0 <= start <= end <= length
reversed borrow range out of bounds: expected 0 <= start <= end <= length
past borrow range out of bounds: expected 0 <= start <= end <= length
outside borrow range out of bounds: expected 0 <= start <= end <= length
span 4 4
empty 0
empty borrow range index out of bounds
mark 1
mark 3
read borrow range index out of bounds
updated -1 borrow range index out of bounds
updated 0 2 30
updated 1 2 40
updated 2 borrow range index out of bounds
[10, 30, 40, 40]
cleanup
inner borrow range index out of bounds
outer borrow range index out of bounds [10, 30, 40, 40]
41
[10, 30, 41, 40]
maximum borrow range index out of bounds
boolean loan index must be i32
[10, 30, 41, 40]
'''

# Caller arguments decide storage identity and overlap. A caught conflict
# must identify the first borrow, including its original binding position.
BORROW_CONFLICTS = '''fn elem(a:i32[],b:i32[],i:i32,j:i32):i32 {
    const p=&a[i]
    const q=&b[j]
    raw p[0]+=raw q[0]
    return raw p[0]
}
fn ranges(a:i32[],b:i32[],i:i32,j:i32):i32 {
    const p=&a[0..i]
    const q=&b[j..4]
    raw p[0]+=raw q[0]
    return raw p[0]
}
fn shared(a:i32[],b:i32[],i:i32,j:i32):i32 {
    const p=&a[0..i]
    const q=&b[j..4]
    return raw p[0]+raw q[0]
}
fn mixed(a:i32[],b:i32[],i:i32,j:i32):i32 {
    const p=&a[0..i]
    const q=&b[j]
    raw q[0]+=raw p[0]
    return raw q[0]
}
fn gap(a:i32[],b:i32[],i:i32):i32 {
    const p=&a[0..4]
    const q=&b[i..i]
    raw p[0]+=q.length
    return raw p[0]
}
const a:i32[]=[1,2,3,4]
const b:i32[]=[1,2,3,4]
print("elements",elem(a,b,0,0),elem(a,a,1,0))
try {print(elem(a,a,1,1))} catch(e) {print(e)}
print("ranges",ranges(a,b,2,1),ranges(a,a,2,2))
try {print(ranges(a,a,2,1))} catch(e) {print(e)}
print("shared",shared(a,a,2,1),a,b)
print("mixed",mixed(a,a,2,2))
try {print(mixed(a,a,2,1))} catch(e) {print(e)}
print("empty",gap(a,a,1),gap(a,a,4),a)
{
    const p=&a[1]
    const q=&a[1]
    print("read",raw p[0],raw q[0])
}
{
    const p=&a[0..3]
    const q=&a[1..1]
    raw p[0]+=q.length
    print("gap",raw p[0])
}
fn ordinaryRead(a:i32[],b:i32[],i:i32) {
    const p=&a[0..2]
    print("read",b[i])
    raw p[0]++
}
fn ordinaryWrite(a:i32[],b:i32[],i:i32) {
    const p=&a[1]
    b[i]=99
    print("write",raw p[0])
}
ordinaryRead(a,b,1)
ordinaryRead(a,a,2)
try {ordinaryRead(a,a,1)} catch(e) {print(e)}
ordinaryWrite(a,b,1)
ordinaryWrite(a,a,2)
try {ordinaryWrite(a,a,1)} catch(e) {print(e)}
print(a,b)
{
    const p=&a[0..2]
    {
        print(raw p[1])
        const q=&a[1]
        raw q[0]++
    }
    print(a)
}
'''
BORROW_CONFLICTS_OUTPUT = b'''elements 2 4
borrow conflict: element read conflicts with exclusive write borrow of 'a' at 2:13
ranges 4 7
borrow conflict: element read conflicts with exclusive write borrow of 'a' at 8:13
shared 11 [7, 4, 3, 4] [1, 2, 3, 4]
mixed 10
borrow conflict: element write conflicts with shared read borrow of 'a' at 19:13
empty 7 7 [7, 4, 10, 4]
read 4 4
gap 7
read 2
read 10
borrow conflict: element read conflicts with exclusive write borrow of 'a' at 52:13
write 4
write 4
borrow conflict: element write conflicts with shared read borrow of 'a' at 57:13
[9, 4, 99, 4] [1, 99, 3, 4]
4
[9, 5, 99, 4]
'''

# The resize guard must run before evaluating a push argument. A rejected
# call leaves args untouched and takes priority over a failing remainder.
BORROW_RESIZE = '''fn grow(a:i32[],b:i32[],args:i32[],i:i32) {
    const p=&a[i]
    print("pushed",b.push(args.pop()))
    raw p[0]++
}
fn shrink(a:i32[],b:i32[],i:i32) {
    const p=&a[0..i]
    print("popped",b.pop())
    print("length",p.length)
}
fn failArg(a:i32[],b:i32[],d:i32) {
    const p=&a[0]
    b.push(2%d)
    print(raw p[0])
}
const a:i32[]=[1,2]
const b:i32[]=[1,2]
const args:i32[]=[9,8]
try {grow(a,a,args,0)} catch(e) {print("grow",e,a,args)}
grow(a,b,args,0)
print(a,b,args)
try {shrink(a,a,2)} catch(e) {print("shrink",e,a)}
try {shrink(a,a,0)} catch(e) {print("empty",e,a)}
shrink(a,b,0)
print(a,b)
try {failArg(a,a,0)} catch(e) {print("rhs",e,a)}
try {failArg(a,b,0)} catch(e) {print("different",e,b)}
const empty:i32[]=[]
try {shrink(empty,empty,0)} catch(e) {print("empty array",e,empty)}
'''
BORROW_RESIZE_OUTPUT = b'''grow borrow conflict: array resize conflicts with exclusive write borrow of 'a' at 2:13 [1, 2] [9, 8]
pushed 3
[2, 2] [1, 2, 8] [9]
shrink borrow conflict: array resize conflicts with shared read borrow of 'a' at 7:13 [2, 2]
empty borrow conflict: array resize conflicts with shared read borrow of 'a' at 7:13 [2, 2]
popped 8
length 0
[2, 2] [1, 2]
rhs borrow conflict: array resize conflicts with shared read borrow of 'a' at 12:13 [2, 2]
different remainder by zero [1, 2]
empty array borrow conflict: array resize conflicts with shared read borrow of 'a' at 7:13 []
'''

# An outer borrow is still needed by the next iteration. A borrow created
# inside restart's loop ends after its last use in the current iteration.
BORROW_LOOPS = '''fn cycle(a:i32[],b:i32[],enabled:bool) {
    const p=&a[0..2]
    for i in 0..2 {
        print("read",i,raw p[i])
        if !enabled {continue}
        if i==0 {b.push(7);continue}
        print("popped",b.pop())
    }
    print("after",a.push(8))
}
fn nested(a:i32[],b:i32[]) {
    const p=&a[0]
    for i in 0..2 {
        for j in 0..2 {
            if j==0 {continue}
            raw p[0]++
            if i==0 {print("pop",b.pop())}
        }
    }
    print("done",a.push(9))
}
const a:i32[]=[1,2]
const b:i32[]=[1,2]
try {cycle(a,a,true)} catch(e) {print("cycle",e,a)}
cycle(a,b,true)
cycle(a,a,false)
print(a,b)
try {nested(a,a)} catch(e) {print("nested",e,a)}
nested(a,b)
print(a,b)
{
    const p=&a[0..2]
    if a.length>1 {
        print("last",raw p[1])
        const q=&a[1]
        raw q[0]++
        print("reborrow",a.push(10))
    }
    print(a)
}
fn repeat(a:i32[],b:i32[]) {
    const p=&a[0]
    let remaining=2
    while remaining>0 {
        remaining--
        print("while",raw p[0])
        if remaining>0 {b.pop();continue}
    }
    print("exit",a.push(5))
}
try {repeat(a,a)} catch(e) {print(e,a)}
repeat(a,b)
print(a,b)
fn restart(a:i32[]) {
    for i in 0..3 {
        const p=&a[0]
        if i==1 {continue}
        print("use",raw p[0])
        const q=&a[0]
        raw q[0]++
        a.push(i)
    }
}
const data:i32[]=[1]
restart(data)
print(data)
'''
BORROW_LOOPS_OUTPUT = b'''read 0 1
cycle borrow conflict: array resize conflicts with shared read borrow of 'a' at 2:13 [1, 2]
read 0 1
read 1 2
popped 7
after 3
read 0 1
read 1 2
after 4
[1, 2, 8, 8] [1, 2]
nested borrow conflict: array resize conflicts with exclusive write borrow of 'a' at 12:13 [2, 2, 8, 8]
pop 2
done 5
[4, 2, 8, 8, 9] [1]
last 2
reborrow 6
[4, 3, 8, 8, 9, 10]
while 4
borrow conflict: array resize conflicts with shared read borrow of 'a' at 42:13 [4, 3, 8, 8, 9, 10]
while 4
while 4
exit 7
[4, 3, 8, 8, 9, 10, 5] []
use 1
use 2
[3, 0, 2]
'''

# break and a single counted iteration cannot revisit the borrow. In contrast,
# continue in a classic for still runs its step before the next condition.
BORROW_CONTROL = '''fn early(a:i32[]) {
    const p=&a[0]
    for i in 0..3 {
        print("break",raw p[0])
        a.push(7)
        break
    }
}
fn once(a:i32[]) {
    const p=&a[1]
    for i in 4..5 {
        print("once",i,raw p[0])
        a.push(7)
    }
}
fn steps(a:i32[],b:i32[]) {
    const p=&a[0]
    for(let i=0;i<2;i+=raw p[0]) {
        if i==0 {b.push(7);continue}
        print("step",i)
    }
    print("exit",a.push(8))
}
fn repeat(a:i32[],b:i32[]) {
    const p=&a[0]
    let i=0
    do {
        i++
        print("do",i,raw p[0])
        if i==1 {b.pop();continue}
    } while (i<2)
    print("exit",a.push(9))
}
const values:i32[]=[1,2]
const other:i32[]=[1,2]
early(values)
once(values)
print(values)
try {steps(values,values)} catch(e) {print("step",e,values)}
steps(values,other)
print(values,other)
try {repeat(values,values)} catch(e) {print("do",e,values)}
repeat(values,other)
print(values,other)
{
    const a:i32[]=[1,2]
    const p=&a[0]
    {const a:i32[]=[9];a.push(4)}
    print("outer",raw p[0])
}
'''
BORROW_CONTROL_OUTPUT = b'''break 1
once 4 2
[1, 2, 7, 7]
step borrow conflict: array resize conflicts with shared read borrow of 'a' at 17:13 [1, 2, 7, 7]
step 1
exit 5
[1, 2, 7, 7, 8] [1, 2, 7]
do 1 1
do borrow conflict: array resize conflicts with shared read borrow of 'a' at 25:13 [1, 2, 7, 7, 8]
do 1 1
do 2 1
exit 6
[1, 2, 7, 7, 8, 9] [1, 2]
outer 1
'''

# Loading the same module through two paths must initialize it only once.
# The second module deliberately gives add a different effect.
BORROW_OPS = '''print("loaded ops")
export fn add(p,n:i32) {raw p[0]+=n}
export fn read(p)=>raw p[0]
export fn at(a:i32[],i:i32)=>&a[i]
export fn window(a:i32[],lo:i32,hi:i32)=>&a[lo..hi]
export fn twice(n:i32):i32=>n+n
export struct Pair { x:i32,y:i32 }
export fn first(pair:Pair)=>&pair.x
fn hidden(p)=>raw p[0]
'''
BORROW_OTHER = '''export fn add(p,n:i32) {raw p[0]-=n}
'''
BORROW_IMPORTS = '''import {add as bump,read as get,at as item,window as part,twice} from "./borrow-ops"
import {Pair,first} from "./borrow-ops.jx"
import {add as sub} from "./borrow-other"
fn tick(i:i32):i32 {print("arg",i);return i}
fn local():i32 {
    let x=40
    bump(&x,tick(5))
    const p=&x
    sub(p,tick(3))
    return get(p)
}
print("local",local(),twice(6))
{
    const values:i32[]=[1,2,3,4]
    const p=item(values,tick(1))
    bump(p,8)
    print("point",get(p))
    print(values)
    sub(&values[0],1)
    const span=part(values,tick(1),tick(3))
    bump(span,2)
    raw span[1]+=get(span)
    print("range",span.length,get(span))
    print(values)
}
{
    const pair:Pair=Pair{x:4,y:5}
    const x=first(pair)
    bump(x,6)
    sub(&pair.y,2)
    print("fields",get(x))
    print(pair.x,pair.y)
}
'''
BORROW_IMPORTS_OUTPUT = b'''loaded ops
arg 5
arg 3
local 42 12
arg 1
point 10
[1, 10, 3, 4]
arg 1
arg 3
range 2 12
[0, 12, 15, 4]
fields 10
10 3
'''

# An importer can use the projections without any explicit & or raw syntax.
# Dynamic guards must refer to the binding in the caller, not the helper.
BORROW_IMPORTED_GUARDS = '''import {add,read,at,window} from "./borrow-ops"
fn update(a:i32[],b:i32[],i:i32,j:i32):i32 {
    const p=at(a,i)
    const q=at(b,j)
    add(p,read(q))
    return read(p)
}
fn change(a:i32[],b:i32[],i:i32) {
    const p=window(a,1,3)
    b[i]=8
    add(p,1)
}
const a:i32[]=[1,2,3]
const b:i32[]=[1,2,3]
print(update(a,b,0,0),update(a,a,1,0))
try {print(update(a,a,1,1))} catch(e) {print(e)}
change(a,b,1)
change(a,a,0)
try {change(a,a,2)} catch(e) {print(e)}
try {const bad=at(a,3);print("unexpected")} catch(e) {print(e)}
try {const bad=window(a,0,4);print("unexpected")} catch(e) {print(e)}
print(a,b)
'''
BORROW_IMPORTED_GUARDS_OUTPUT = b'''loaded ops
2 4
borrow conflict: element read conflicts with exclusive write borrow of 'a' at 3:13
borrow conflict: element write conflicts with exclusive write borrow of 'a' at 9:13
index out of bounds
borrow range out of bounds: expected 0 <= start <= end <= length
[8, 6, 3] [1, 8, 3]
'''

# The scalar argument of each helper must run once despite two references.
BORROW_EFFECTS = '''struct Box {value:i32}
let shared:i32=6
let calls=0
fn tick(n:i32):i32 {calls++;print("arg",n);return n}
fn twice(p,n:i32) {raw p[0]+=n+n}
fn formula(p,n:i32)=>raw p[0]+n*n
fn ordinary() {shared++;print("call",shared)}
fn local() {
    let x:i32=5
    const p=&x
    ordinary()
    twice(n:tick(3),p:p)
    print("formula",formula(p,tick(4)))
    print("local",x,calls)
}
fn released() {
    const a:i32[]=[2,3]
    const p=&a[0]
    raw p[0]++
    ordinary()
    const b:Box=Box{value:7}
    const q=&b.value
    raw q[0]+=2
    ordinary()
    print("after",a,b.value,shared)
}
local()
released()
{
    const r=&shared
    raw r[0]++
    ordinary()
    print("global",shared)
}
'''
BORROW_EFFECTS_OUTPUT = b'''call 7
arg 3
arg 4
formula 27
local 11 2
call 8
call 9
after [3, 3] 9 9
call 11
global 11
'''

# The API, its client and the entry point see one Pair through different
# aliases. The twin has the same spelling and fields but a different owner.
BORROW_NOMINAL_MODULES = {
    "borrow-types.jx": '''print("types")
export struct Pair {x:i32,y:i32}
export struct Label {x:string}
''',
    "borrow-twin.jx": '''export struct Pair {x:i32,y:i32}
''',
    "borrow-api.jx": '''import {Pair as Row} from "./borrow-types"
export fn left(v:Row)=>&v.x
export fn add(p,q){raw p[0]+=raw q[0]}
export fn point(a:i32[],i:i32)=>&a[i]
export fn fixed(a:[i32;2])=>&a[0..2]
export fn inc(p){raw p[0]++}
''',
    "borrow-client.jx": '''import {Pair as Item} from "./borrow-types.jx"
import {left as first,add} from "./borrow-api"
fn right(v:Item)=>&v.y
export fn update(v:Item):i32 {
    const p=first(v)
    const q=right(v)
    add(p,q)
    return v.x
}
''',
}
BORROW_NOMINAL = '''import {Pair as Box} from "./borrow-types"
import {Pair as Alias} from "./borrow-types.jx"
import {Pair as Twin} from "./borrow-twin"
import {update} from "./borrow-client"
import {left,point,fixed} from "./borrow-api"
{
    const v=Box{x:12,y:30}
    print(update(v),v.x)
    {const v=Twin{x:4,y:6};print(v.x,v.y)}
    const p=left(v)
    raw p[0]++
    const w:Alias=Alias{x:1,y:2}
    const q=left(w)
    raw q[0]+=3
    print(v.x,w.x)
}
{
    const a:i32[]=[11,22]
    {
        const a:[i32;2]=[3,4]
        const span=fixed(a)
        raw span[1]+=raw span[0]
        print(span.length)
        print(a)
    }
    const p=point(a,1)
    raw p[0]+=5
    print(a)
}
{
    let x:i32=3
    const p=&x
    {const p=8;print(p)}
    raw p[0]+=2
    print(raw p[0])
}
'''
BORROW_NOMINAL_OUTPUT = b'''types
42 42
4 6
43 4
2
[3, 7]
[11, 27]
8
5
'''

BORROW_FIELD_GUARDS = '''import {Pair as A} from "./borrow-types"
import {Pair as B} from "./borrow-types.jx"
import {left,inc} from "./borrow-api"
fn read(a:A,b:B){
    const p=left(a)
    print("read",b.x)
    inc(p)
}
fn write(a:A,b:B){
    const p=left(a)
    b.x++
    inc(p)
}
fn both(a:A,b:B){
    const p=left(a)
    const q=left(b)
    raw p[0]+=raw q[0]
}
fn other(a:A,b:B){
    const p=left(a)
    b.y++
    inc(p)
}
const v=A{x:1,y:10}
const w=B{x:1,y:10}
read(v,w)
print(v.x,w.x)
write(v,w)
print(v.x,w.x)
both(v,w)
print(v.x,w.x)
try {read(v,v)} catch(e) {print(e)}
try {write(v,v)} catch(e) {print(e)}
try {both(v,v)} catch(e) {print(e)}
print(v.x,w.x)
other(v,v)
print(v.x,v.y)
{
    const a=A{x:1,y:2}
    const p=left(a)
    raw p[0]++
    a.x=raw p[0]+1
    print(a.x)
}
'''
BORROW_FIELD_GUARDS_OUTPUT = b'''types
read 1
2 1
3 2
5 2
borrow conflict: field read conflicts with exclusive write borrow of 'a.x' at 5:13
borrow conflict: field write conflicts with exclusive write borrow of 'a.x' at 10:13
borrow conflict: read borrow conflicts with exclusive write borrow of 'a.x' at 15:13
5 2
6 11
3
'''

# Admission and each store check the current value before changing the slot.
SCALAR_LOAN_ERROR = "slot borrow requires a scalar value; use &array[index] for elements"
BORROW_DYNAMIC = '''fn replace(x,value) {
    try {
        const p=&x
        print("read",raw p[0])
        raw p[0]=value
        print("wrote",raw p[0])
    } catch(e) {print("replace",e)}
    print("after",x)
}
replace(7,9)
replace(1.25,4294967296)
replace(4294967296,0.5)
replace(null,3)
replace(4,null)
replace("text",true)
replace(8,[99])
replace(6,{n:42})
replace([4],3)
replace({n:5},2)
fn admit(x) {const p=&x;print("unexpected")}
try {admit([1])} catch(e) {print("unused",e)}
{
    let n=2147483647
    try {const p=&n;raw p[0]++} catch(e) {print(e)}
    print(n)
}
fn typed(a:i32[],value) {
    let x:i32=4
    try {const p=&a[0];x=value;raw p[0]++} catch(e){print(e)}
    print(x,a)
}
typed([7],1.5)
typed([7],9.0)
'''
BORROW_DYNAMIC_OUTPUT = f'''read 7
wrote 9
after 9
read 1.25
wrote 4294967296
after 4294967296
read 4294967296
wrote 0.5
after 0.5
replace {SCALAR_LOAN_ERROR}
after null
read 4
replace {SCALAR_LOAN_ERROR}
after 4
read text
wrote true
after true
read 8
replace {SCALAR_LOAN_ERROR}
after 8
read 6
replace {SCALAR_LOAN_ERROR}
after 6
replace {SCALAR_LOAN_ERROR}
after [4]
replace {SCALAR_LOAN_ERROR}
after {{n: 5}}
unused {SCALAR_LOAN_ERROR}
i32 overflow
2147483647
expected an in-range i32 integer
4 [7]
9 [8]
'''.encode()

BORROW_NESTED = '''struct Cell {x:i32}
fn element(a:i32[],value,show:bool) {
    const p=&a[0]
    print("element",show ? value : "skip")
    raw p[0]++
}
fn field(a:Cell,value,show:bool) {
    const p=&a.x
    print("field",show ? value : "skip")
    raw p[0]++
}
const a:i32[]=[10]
const box=Cell{x:20}
element(a,7,true)
element(a,{inner:[a]},false)
try {element(a,{inner:[a]},true)} catch(e) {print("blocked",e)}
field(box,"text",true)
field(box,[{inner:box}],false)
try {field(box,[{inner:box}],true)} catch(e) {print("blocked",e)}
print("after",a,box.x)
fn shared(a:i32[],value) {
    const p=&a[0]
    print("shared",value,raw p[0])
}
shared(a,[a])
fn index(a:i32[],b:i32[],i) {
    const p=&a[0]
    print(b[i])
    raw p[0]++
}
try {index(a,a,[0])} catch(e){print(e)}
fn offset(a:i32[],i) {const p=&a[0..1];raw p[i]++}
try {offset(a,[1])} catch(e) {print(e)}
print(a)
fn property(a:Cell,b) {
    const p=&a.x
    print("property",b.v)
    raw p[0]++
}
property(box,{v:8})
try {property(box,{v:[box]})} catch(e) {print(e)}
print(box.x)
'''
BORROW_NESTED_OUTPUT = f'''element 7
element skip
blocked {SCALAR_LOAN_ERROR}
field text
field skip
blocked {SCALAR_LOAN_ERROR}
after [12] 22
shared [[12]] 12
loan index must be i32
loan index must be i32
[12]
property 8
{SCALAR_LOAN_ERROR}
23
'''.encode()

BORROW_PATTERNS = '''fn show([n],{value:m}) {
    let x=n
    const p=&x
    {const [p]=[m];print("array",p)}
    raw p[0]+=m
    {const {value:p}={value:12};print("object",p)}
    {const [x]=[13];print("owner",x)}
    {const {value:x}={value:14};print("owner",x)}
    for {x:p} in [{x:2}] {print("loop",p)}
    print("restored",raw p[0])
}
show([3],{value:4})
for n in [1,2] {const p=&n;print(raw p[0])}
'''
BORROW_PATTERNS_OUTPUT = b'''array 4
object 12
owner 13
owner 14
loop 2
restored 7
1
2
'''
# A store may follow a borrow's final read in the same statement, and a
# writing helper may run as a classic for init or step, like the seed VM.
BORROW_LAST_USE = '''struct P {x:i32,y:i32}
fn inc(p){raw p[0]++;}
fn twice(p){raw p[0]+=2;}
const a:i32[]=[0,0]
{const r=&a[0];a[0]=raw r[0]+1;print("element",a)}
{const r=&a[0];a[raw r[0]]=7;print("index",a)}
{let n=3;const p=&n;n=raw p[0]+1;print("slot",n)}
{let n=1;const r=&n;n+=raw r[0];print("update",n)}
{const w=&a[0];raw w[0]=1;a[0]=raw w[0]+1;print("exclusive",a)}
{const p=P{x:1,y:0};const r=&p.x;p.x=raw r[0]+1;print("field",p.x)}
{let x=0;for (inc(&x);x<3;inc(&x)) {print("step",x)};print("after",x)}
{let x=0;for (let i=0;i<3;twice(&x)) {i++};print("twice",x)}
{const p=P{x:0,y:0};for (;p.x<2;inc(&p.x)) {};print("field step",p.x,p.y)}
'''
BORROW_LAST_USE_OUTPUT = b'''element [1, 0]
index [1, 7]
slot 4
update 2
exclusive [2, 7]
field 2
step 1
step 2
after 3
twice 6
field step 2 0
'''

STEP = "interface Step {call(n:i32):i32}\n"
# Only jxc supports exception syntax. Check explicit output independently
# of the seed, including messages that must not appear on stderr.
EXCEPTIONS = '''import {readText} from "std.fs"
interface Note {call():string}
fn later():Note {
    try {throw "keep"} catch(e) {return fn Note()=>e}
}
fn second() {throw "secondary"}
fn nested() {
    try {throw "inner"} catch(e) {print("cleanup",e)}
    throw "suppressed"
}
fn deep(n:i32):i32 {
    if n==0 {throw "原始" + "错误"}
    return deep(n-1)
}
fn work():string {
    let count=2
    errdefer print("outer failed")
    defer print("outer done")
    try {
        count+=3
        defer print("last")
        defer nested()
        errdefer print("first")
        print(8,1+deep(100000))
        return "unreachable"
    } catch(e) {
        defer print("handler",count)
        return e
    }
}
fn leave():string {
    try {
        errdefer print("survived")
        defer second()
        errdefer print("skipped")
        return "cancelled"
    } catch(e) {return e}
}
fn pass():i32 {
    try {defer print("ok");return 42} catch(e) {return 0}
}
fn retry(n:i32):i32 {
    try {
        if n==0 {throw "bottom"}
        return 1+retry(n-1)
    } catch(e) {return 0}
}
const e="outside"
print(work())
print(pass(),leave(),retry(100))
try {
    try {throw "one"} catch(e) {defer print("rethrown");throw e+"!"}
} catch(e) {print(e)}
const saved=later()
print(e,saved())
for i in 0..5 {
    try {
        defer print("step",i)
        if i==0 {continue}
        if i==2 {break}
        print(1%0)
    } catch(e) {print(e)}
}
try {
    const data,err=readText("missing.input",16)
    if err!=null {print(err)} else {print(data)}
} catch(e) {print("unexpected")}
try {print(JSON.parse("{"))} catch(e) {print(e)}
try {throw 1} catch(e) {print(e)}
try {print(2147483647+1)} catch(e) {print(e)}
try {throw ""} catch(e) {print(e.length)}
fn throw(x:string) {print(x)}
throw("call")
try {throw ("payload")} catch(msg) {print(msg)}
fn guarded(n:i32) {
    if n==0 {throw "outer"}
    try {return} catch(err) {print("stale handler")}
}
try {guarded(1);guarded(0)} catch(err) {print(err)}
const bounds:i32[]=[3,7]
for i in [-1,2] {
    try {print(bounds[i])} catch(e) {print("read",i,e)}
    try {print("甲🙂"[i])} catch(e) {print("text",i,e)}
    try {bounds[i]+=bounds.pop()} catch(e) {print("update",i,e,bounds)}
}
fn shrink(a:i32[]) {a.pop()}
fn before(a:i32[]):i32 {defer shrink(a);return a.length}
const pair:i32[]=[3,7]
print(before(pair),pair)
const empty:i32[]=[]
try {print(before(empty))} catch(e) {print(e)}
try {
    errdefer print("cleanup continued")
    defer shrink(empty)
    throw "original"
} catch(e) {print(e)}
print("end")
'''
CAUGHT = '''first
cleanup inner
last
handler 5
outer done
原始错误
ok
survived
42 secondary 100
rethrown
one!
outside keep
step 0
step 1
remainder by zero
step 2
NotFound
JSON.parse at byte 1: expected a quoted object key
throw expects a string
i32 overflow
0
call
payload
outer
read -1 index out of bounds
text -1 index out of bounds
update -1 index out of bounds [3, 7]
read 2 index out of bounds
text 2 index out of bounds
update 2 index out of bounds [3, 7]
2 [3]
cannot pop an empty array
cleanup continued
original
end
'''.encode()
SHELF = '''import { HashMap as Table } from "std.collections"
export fn make():Table<string,int32> => Table<string,i32>()
export fn add(table:Table<string,i32>,key:string):i32 {
    table.set(key,table.getOr(key,0)+1)
    return table.get(key)
}
'''
CONTAINERS = '''import {Map, HashMap as H, Set, HashSet as Seen, Vector, Queue, Stack} from "std.collections"
import {fromCode} from "std.ascii"
import {make,add} from "./shelf"
const counts:Map<string,i32> = make()
const other:H<string,i32> = Map<string,int32>()
const zero=fromCode(0)
for key in ["","梨","梨"+zero,"梨🎯","梨"+zero+"🎯"] {add(counts,key)}
print(counts,add(counts,"梨"+zero),add(other,"梨"),counts.values(),other.values())
print(JSON.has(counts,"_keys"),JSON.has(counts,"#_keys"))
const m:Map<i32,i32> = H<i32,int32>()
const s:Seen<i32> = Set<i32>()
for i in 0..257 {m.set(i*8,i);s.add(i*8)}
const before=m.keys()
for i in 0..250 {m.delete(i*8);s.delete(i*8)}
m.set(8,1)
s.add(8)
print(before.length,before[0],m.keys(),s.values(),m.get(8),m.clear(),s.clear())
const long=Map<i64,string>()
long.set(1,"low")
long.set(4294967297,"high")
print(long.get(4294967297),long.get(1))
const flags=Map<bool,f64>()
flags.set(true,1.25)
print(flags.getOr(false,0.5),flags.get(true))
const q=Queue<i32>()
const stack=Stack<i32>()
const v=Vector<i32>()
v.reserve(10)
for i in 0..257 {q.enqueue(i);stack.push(i);v.push(i)}
for i in 0..128 {q.dequeue();q.enqueue(i+257)}
print(q.peek(),q.size(),q.values()[256],stack.pop(),stack.peek(),v.size())
print(v.remove(1),v.swapRemove(2),v.get(2),v.shrinkToFit(),v.clear(),v.capacity())
print(q.clear(),q.dequeueOr(-1),stack.clear(),stack.peekOr(-2),v.popOr(-3))
'''
PAIRED = '''import {readText as load} from "std.fs"
interface Read {call():string}
fn snapshotReader(path:string):Read {
    const text,err=load(path,16)
    if err!=null {const reason=err;return fn Read()=>reason}
    const data=text
    return fn Read()=>data
}
const loaded=snapshotReader("known.input")
const absent=snapshotReader("missing.input")
print(loaded(),absent())
fn read(path:string):string {
    const text,err=load(path,16)
    return null!=err ? err : text
}
fn guard(path:string):string {
    const text,err=load(path,16)
    if !(err==null) {return err}
    defer print(text)
    return text
}
fn snapshot(path:string) {
    const text,err=load(path,16)
    if err==null {print(text)} else {print(err)}
    while null==err {print(text);break}
    for (let i=0;err==null;i++) {print(text);break}
}
for file in ["missing.input","known.input"] {
    const text,err=load(file,16)
    if err!=null {continue}
    print(text)
}
print(read("known.input"),read("missing.input"))
print(guard("known.input"),guard("missing.input"))
snapshot("known.input")
snapshot("missing.input")
'''
GENERICS = '''class Box<A>(value:A) {
    exchange(A:A):A {const old:A=value;value=A;return old}
}
class Pair<T>(x:T,y:T,seq:i32)
let log=0
fn mark(n:i32):i32 {log=log*10+n;return n}
const a=Pair(seq:mark(2),y:true,x:false)
const b=Pair<i32>(y:mark(4),seq:mark(1),x:mark(3))
print(log,a.x,a.y,a.seq,b.x,b.y,b.seq)
const number:Box<int64> = Box(4294967297)
const flag=Box(false)
const word=Box("ok")
print(number.exchange(1),number.value << 32,flag.exchange(true),word.exchange("yes"),word)
const x=Box(1.25)
const y=Box<f64>(2)
print(x.value+y.value)
interface Step {call(n:i32):i32}
fn change(cell:Box<i32>):Step => fn Step(n) => cell.exchange(n)
const cell=Box(7)
const replace=change(cell)
print(replace(11),cell.value)
class Unused<T>(value:T)
'''
FACTORY = '''export interface Step {call(n:i32):i32}
let scale:i32=2
export fn make(x:i32):Step=>fn Step(n)=>x+scale*n
export fn update():i32 {scale++;return scale}
'''
CALLBACKS = '''import {make as imported, update} from "./factory"
interface Step {call(n:i32):i32}
let reads=0
fn initial():i32 {reads++;return 5}
fn make(x:i32=initial(), y:i32=x+1):Step {
    const outer=fn Step(n) {x+=n;return x+y}
    {let x:i32=100;const inner=fn Step(n)=>x+n;print(inner(1),outer(1),x)}
    x++
    return outer
}
const f=make()
const alias=f
print(alias(n:2),f(1),reads,f,alias==f)
const saved:Step[]=[]
fn collect(i:i32):i32 {
    if i==3 {return i}
    saved.push(fn Step(n)=>i+n)
    return collect(i+1)
}
print(collect(0),saved[0].call(0),saved[1].call(0),saved[2].call(0))
for i in 0..3 {
    let x:i32=i
    saved.push(fn Step(n){x+=n;return x})
}
print(saved[3].call(10),saved[4].call(10),saved[5].call(10))
fn compose(f:Step):Step {
    const next=fn Step(n)=>f(n)+1
    return fn Step(n)=>next(next(n))
}
fn twice(x:i32):i32=>x*2
const g=compose(fn Step from twice)
print(g(3),JSON.has(g,"#capture1"))
const scale=100
const h=imported(4)
print(h.call(3),update(),h.call(3))
fn count(start:i32):Step {
    return fn Step(n) {
        defer print(start)
        start+=n
        return start
    }
}
const inc=count(3)
print(inc(2),inc(4))
'''
PARTS = '''const seed=7
class Hidden(n:i32=seed) { value(x:i32=n+seed):i32=>x }
export class Bundle(...Hidden as part) {partValue()=>part.value()}
'''
COMPOSE = '''import {Bundle as Kit} from "./parts"
class Counter(n:i32) {
    change(delta:i32=1) { n+=delta;return this }
    combine([a,b]:[i32;2],x:i32=n,y:i32=x+1)=>a+b+x*10+y
}
class Box(tag:i32,...Counter(tag) as part):Kit {
    read()=>this.part.n
    other(part:i32=partValue())=>part+this.part.n
}
const b=Box(4)
const first=b.change()
print(first.n,b.combine([3,1],y:7),b.read(),b.other(),b.partValue())
print(first==b.change(2),first.n,Box(4).read(),b)
print(JSON.has(b,"part"),JSON.has(b,"#m0.Box.part"),JSON.has(b,"tag"),JSON.stringify(JSON.parse('{"#ok":true}')))
let log=0
fn mark(x:i32):i32 {log=log*10+x;return x}
class Bin(a:i32,b:i32=mark(5)) {get()=>a*10+b}
class Crate(...Bin(b:mark(2),a:mark(3)),label:i32,...Clock) {read()=>get()+tick()}
class Clock(t:i32=mark(4)) {tick()=>t}
let box=Crate(label:mark(1))
print(log,box.read(),box)
interface Step {go(n:i32):i32}
class Mirror { go(n:i32)=>n==0 ? 42 : t.go(n-1) }
class Task(...Mirror):Step
const t=Task()
print(t.go(100000))
'''
CLEANUPS = '''import {show as later} from "./cleanup-lib"
fn mark(n:i32):i32 { print("capture",n); return n }
defer print("outer")
{
    let x=7
    let a:i32[]=[1]
    defer print(x,a)
    defer later(mark(1))
    errdefer print(mark(2))
    x=8
    a.push(2)
    a=[0]
    print("body",x,a)
}
for i in 0..4 {
    defer print("iteration",i)
    switch (i) {
        case 0: defer print("case 0");
        case 1: defer print("case 1"); continue;
        default: defer print("switch"); break;
    }
    { defer print("loop"); break }
}
for(let n=0;n<2;n++) { defer print("step",n); continue }
let k=0
do {defer print("do",k);k++} while (k<2)
while k>0 {defer print("while",k);k--;if k==1 {continue};break}
fn put(a:i32[],n:i32)=>a.push(n)
fn descend(a:i32[],n:i32):i32 {
    defer put(a,n)
    return n==0 ? a.length : descend(a,n-1)
}
fn tail(n:i32):i32 {
    if n==0 {defer print(7);return 0}
    if n==2 {defer print(2);return tail(n-1)}
    return tail(n-1)
}
const a:i32[]=[]
print(descend(a,3),a,tail(100000))
class Base {get()=>1}
class Child:Base {get()=>2}
fn choose(x:bool):Base {defer print("choose");return x ? Base() : Child()}
print(choose(false).get())
'''
CONTRACT = '''class Key(id:i32)
export interface Codec { transform(x:Key):Key }
export fn run(op:Codec,n:i32):i32 => op.transform(Key(n)).id
export interface View { view():View; read():i32 }
export class Root { view()=>this }
'''
INTERFACES = '''import {Codec as C,run,View as V,View as Alias,Root} from "./contract"
class Key(id:string)
class Twice : C { transform(x){ x.id*=2; return x } }
class Generic { mix(x)=>x+x }
class Numeric : Double,Generic
class More : Numeric { override mix(x)=>super.mix(x)+1 }
interface Double { mix(x:i32):i32 }
print(run(Twice(),6),Generic().mix("x"),Numeric().mix(3),More().mix(x:3))

class Counter(n:i32):Root,V,Step {
    read()=>n
    hit(x){ n+=x; return n }
}
class Less:Counter { override hit(x)=>super.hit(-x) }
interface Step { read():i32; hit(x:i32):i32 }
const a=Counter(0)
const b=Less(10)
let cells:Step[]=[a,b]
const alias=cells
for s,i in cells {
    if i==0 { alias[1]=a; alias.push(b) }
    print(s.hit(x:2))
}
for item in cells { print(item.read(),alias.pop().read()) }
const pair:[Step;2]=[b,a]
fn choose(flag:bool):Alias => flag ? a : b
print(choose(true).view()==a,choose(false).view()==b,pair[0].hit(1),pair[1].hit(1),pair)
interface Hop { jump(n:i32):i32 }
class Left : Hop { jump(n)=>n==0 ? 11 : turn(n-1) }
class Right : Hop { jump(n)=>n==0 ? 22 : turn(n-1) }
const hops:[Hop;2]=[Left(),Right()]
fn turn(n:i32):i32 => hops[n%2].jump(n:n)
print(1+turn(100000),turn(99999)+2)
'''
GRAPHS = '''class Box(item=null)
const a=Box()
const b=Box(a)
const row=JSON.parse('{"count":1}')
const leaf=[b,row]
let shared=leaf
for i in 0..44 { shared=[shared,shared] }
const obj={}
obj.payload=shared
row.count+=3
a.item=7
print(obj.payload==shared,shared[0]==shared[1],leaf[0].item.item,leaf[1].count)
const xs:Box[]=[a,b]
const removed=xs.pop()
removed.item=xs
print(removed.item[0]==a,xs.length)
'''
INHERIT_BASE = '''let calls=0
fn next():i32 { calls++; return calls }
class Key(value:i32)
export class Base(n:i32, key:Key=Key(next()), step:i32=key.value) {
    title():string => "B"
    run():string { n+=step; return title() }
    add(x:i32=1, y:i32=2):Base { n+=x+y; return this }
    tick(left:i32):i32 => left==0 ? n : more(left-1)
    more(left:i32):i32 => tick(left)
}
'''
INHERIT = '''import {Base as A} from "./inherit-base"
fn next()=>999
class Key(value:string)
class Leaf : Gap {
    override title() => super.title()+"L"
    override more(left) { n++; return super.more(left) }
    change() => super.add(y:3)
}
class Gap : Mid
class Mid(extra:i32, bonus:i32=step+extra) : A {
    title() => super.title()+"M"
    run() => super.run()+"!"
    parentTitle() => super.title()
}
class Sibling(n:i32) : A(n,step:5) { title() => "S" }
fn identify(a:A):A => a
const a=Leaf(1,extra:4)
const b=Sibling(3)
let items:A[]=[a,b,A(0)]
for item in items { print(item.run(), item.n, item.key.value) }
print(a.change()==a, a.parentTitle(), a.bonus, identify(a).add(y:2)==a, a.tick(100000))
const literal=Sibling{n:7,step:2,key:a.key}
print(literal.run(), literal.n, literal.key==a.key)

let trace=0
fn mark(x:i32):i32 { trace=trace*10+x; return x }
class Last(c:i32,z:i32=mark(6)):Middle
class Middle(b:i32,y:i32=mark(5)):First
class First(a:i32,x:i32=mark(4))
const last=Last(mark(1),c:mark(3),b:mark(2))
print(trace,last)
trace=0
class Pair(x:i32,y:i32)
class Forward(n:i32):Pair(y:mark(n+1),x:mark(n))
const f=Forward(2)
print(trace,f)
'''
CLASSES = '''let calls = 0
fn next(): i32 { calls++; return calls }
fn pick(x = next(), y = x) => y
fn end() {}
fn early() { return; }
class Counter(value: i32 = next(), name: string = "甲") {
    add(n: i32 = 2): i32 { value += n; return value }
    down(n: i32, acc: i32 = 0): i32 => n == 0 ? acc : down(n - 1, acc + 1)
}
class Other(name: string, value: i32) {
    add(n: i32 = 4): i32 => value + n
}
class Empty
print(pick(null), pick(), pick(3, null), calls, end(), early())
const c = Counter()
const alias = c
alias.value += 1
const d = Other("乙", 10)
print(c.add(), d.add(), alias == c, c == Counter(5), Empty() == Empty())
print(c, d, [c], String(c), c.down(50000), calls)
'''
OBJECTS = '''import {has as exists} from "std.json"
class Box(data = {v:null}) { make() => {data} }
class Lookup { has(a,b) => a+b }
fn shadow(JSON) => JSON.has(2,3)
let calls = 0
fn next() { calls++; return calls }
const a = 7
const obj = {a, b:null, 中文:{d:next()}, last:next()}
const {a:first, 中文, nothing} = obj
print({}, first, 中文, nothing, obj.length, JSON.has(obj,"nothing"))
print(obj.b, JSON.has(obj,"b"), exists(obj,"文"), exists(obj,"中"+"文"))
const before = String(obj)
const alias = obj
fn target() { calls++; return alias }
fn change() { obj.a = 99; return 2 }
target().a += change()
alias.length = 9
obj.b = 6
obj.c = null
obj.中文.d++
obj.e = 4
obj.f = 5
obj.g = 6
obj.h = 7
obj.i = 8
print(calls, before, alias, obj==alias, {}=={}, obj.a, 中文.d, JSON.has(obj,"c"))
let saved = 0
fn pick(source) {
    let {a,b:renamed} = source;
    ({a:renamed,b:a,missing:saved} = source)
    print(a, renamed, saved)
}
pick(obj)
const q = Box()
print(q, q.make(), JSON.has(q,"data"), JSON.has(q,"extra"), shadow(Lookup()))
print([obj], String(alias), obj.length, "甲".length, [1,2].length)
'''
JSON_WRITE = r'''import {stringify as encode} from "std.json"
import {fromCode, toUpper, toLower} from "std.ascii"
import {utf8Length} from "std.unicode"
class Empty()
class Sample(name, data, count = 7)
class Custom { stringify(x) => x + 1 }
fn shadow(JSON) => JSON.stringify(41)
let calls = 0
fn next() { calls++; return calls }
const escaped = "甲🙂" + fromCode(0) + fromCode(31) + fromCode(127) + "\n\t\r\"\\"
const obj = {中文:escaped, note:null, a:next()}
const sample = Sample("東京", [obj, obj])
const before = JSON.stringify(sample)
obj.note = false
obj.b = next()
print(before, before.length, utf8Length(before))
print(encode(sample), calls, shadow(Custom()))
print(JSON.stringify([{}, Empty(), [], true, false, null, -2147483648, 2147483647]))
print(JSON.stringify(""), JSON.stringify(null), JSON.stringify(0))
print(obj.中文 == escaped, sample.data[0] == obj, obj.note, JSON.has(obj,"b"))
let ascii = ""
for i in 0..128 { ascii += fromCode(i) }
print(toUpper(""), toLower(""), ascii.length)
print(encode([ascii, toUpper(ascii), toLower(ascii)]))
let tree = {}
for i in 0..17 { tree = {x:tree,y:tree} }
print(encode({tree}).length)
let deep = {}
for i in 0..63 { deep = {x:deep} }
print(encode(deep).length)
let large = "a"
for i in 0..24 { large += large }
print(encode(large.slice(2,large.length)).length)
'''
INT64 = '''fn bump(x: i64, n: i64 = 1): i64 => x + n
fn small(): int64 => -1
const hi = 9223372036854775807
const lo = -9223372036854775808
const n: i64 = -1
const large = 9007199254740993
print(hi,lo,2147483648,-2147483649,0000000002147483648,0xffffffff)
print(n>>>1,small()>>>1,bump(2147483647),bump(-10,large))
print(i64(0)==0,1==i64(1),n == -1,hi!=hi-1,large>0,-5<n,n>=0,lo<=hi)
print(~n,~hi,-hi,lo%(-1),lo%3,8%i64(-3),i64(-7)%3)
print(lo>>63,lo>>>63,i64(1)<<63,1<<i64(45),i64(-1)>>>0)
print((hi&255) | 256,hi^lo,(hi-10)*0,i64(-2)*2147483647)
print(i32(i64(-2147483648)),i32(n),i32(42),i64(i64(42)),String(hi))
print(JSON.stringify([lo,hi,n,large,{x:i64(1)}]))
let total: i64 = 0
for i in 0..1000 { total += 10000000 }
print(total)
let global: i64 = 0
fn change(n: int64) {
    let local: i64 = n
    local = -1
    n = -1
    global = -1
    print(n>>>1,local>>>1,global>>>1)
    const obj = {local:-1,global:-1}
    ; ({local,global}=obj)
    print(local>>>1,global>>>1)
}
change(2)
class Count(n: i64) {
    set() { n = -1 }
}
const counter = Count(0)
counter.set()
print(counter.n>>>1)
const alias = counter
alias.n = -1
class Other(n: i32)
const other = Other(0)
other.n = -1
print(counter.n>>>1,other.n>>>1)
// Integer literals widen in i64 destinations, as in the seed VM.
fn mix(x: i64, y: i32 = 0): i64 => x + y
const ctx: i64 = 2147483647 + 1
const ctxRows: [[i64;1];2] = [[2147483647 + 1], [true ? -2147483648 - 1 : 0]]
fn widest(): i64 { let v: i64 = 0; v = 2147483647 + 1; v += 0x7fffffff + 1; return v }
fn wideDefault(a: i64 = 2147483647 * 2): i64 => a
struct WideBox { w: i64 }
print(ctx, ctxRows, mix(2147483647 + 1), mix(x: 1, y: 2), widest(), wideDefault(), WideBox{w: 2147483647 + 1}.w)
'''

FLOAT64 = r'''fn half(x: f64): f64 => x / 2
fn minus(x: float64): f64 { x = 7; return x-0.25 }
fn floorValue(): f64 => 3
class Sample(v: f64) { shift() { v += 0.125 } }
const sample = Sample(1)
sample.v = 2
sample.shift()
let n: f64 = 3
n = 4
print(sample.v, n, 1.5+2, 2.5-4, half(7), minus(0), 1/2, 1./4., 2.5*3, -2 / 4)
print(1e4, 1.25E-2, 3.14e+2, 1e-400, 1e400, -1e400, 0.1+0.2, 1_2.5)
print(2.0>1, 3>3.0, 2<3.0, 2.0<=2, 1>=1.0, -0.0==0, 1 != 1.25, 3.5 == 3.5)
print(4.5%2, 7%2.5, -7.5%2, 1e300%2.75, 1%0.0, 2.5%(1/0))
const nan = 0/0
const neg = -0.0
print(1/0, 1/neg, 1/(-neg), neg, nan, nan==nan, nan!=nan, nan==0, nan!=1)
print(nan<=0,nan>=0,nan<1,nan>1,5<=nan,5>=nan,5<nan,5>nan)
print(f64(9007199254740993),i32(42.0),i64(-9223372036854775808.0),String(half(3)))
print(JSON.stringify([sample,n,floorValue(),neg,5e-324,-1.25,1.7976931348623157e308]))
const row = JSON.parse('{"a":3.5,"b":2}')
row.a += 0.25
row.b = row.a / 2
print(row, JSON.stringify(row))
const i: i32 = -5.0
print(i%2, -half(3))
const data = [1.0,2.0,3.0]
data[-0.0] = -1.5
data[3/3] += 0.125
const s = "京都🙂"
print(data[0.0], data, s[1.0], s.slice(-0.0, 4/2))
print(JSON.stringify([0.0, -0.0, [2.0, {a: 3.5}], 42.5]))
print(JSON.stringify([i64(9007199254740993), -0.0, 1.25, 5e-324]))
'''

JSON_READ = r'''import {parse as decode, stringify as encode} from "std.json"
class Local { parse(n) => n+1 }
fn shadow(JSON) => JSON.parse(3)
const row = decode('{"a-b":1,"a":null,"names":["\\uD83D\\uDE42","京都"],"nested":{},"length":9}')
const alias = row
let calls = 0
fn key() { calls++; return "a-b" }
alias[key()] += 5
row.names[1] = "大阪"
alias.nested[""] = true
row["名"+"前"] = row.names[0]
row.nested["a-b"] = 2
row.extra = [false,null]
print(calls, row["a-b"], alias.名前, row.names[0].length, alias.length)
print(JSON.has(alias,"a"), JSON.has(row,"missing"), row["missing"], row.a, row.nested[""])
print(encode(row), row==alias, row==decode(encode(row)), shadow(Local()))
const nums = JSON.parse('[-2147483648,2147483648,9007199254740993,9223372036854775807,-9223372036854775808,1.0,-0,1.25,5e-324,1.7976931348623157e308]')
print(encode(nums), nums[2], String(nums[5]), nums[6], nums[7])
print(nums[2]==decode("9007199254740993"), nums[2]!=decode("9007199254740992"))
print(nums[6]==0, 1==nums[5], nums[5]!=null, nums[6]==decode("0.0"), nums[1]!=1)
const arr: i32[] = decode("[1,2]")
arr.push(3)
print(arr.pop(), arr, decode("null"), decode("true"), decode('"京都"'))
const obj = JSON.parse('{"n":9007199254740993,"a":-9223372036854775808,"f":42.0}')
obj.n += 5
print(obj.n - 1,obj.a%(-1),obj.a>>>1,~obj.a,i32(obj.f),i64(obj.f))
print(JSON.stringify(obj))
print(i64(JSON.parse("-9223372036854775808.0")), i64(JSON.parse("2147483648.0")))
print(JSON.parse("2147483647")+i64(1),JSON.parse("1.0")==1)
print(i64(2)!=false,null==i64(0),true!=i64(1))
'''
STRINGS = '''import { split, replaceAll } from "std.string"
import { utf8Length, utf8ByteAt } from "std.unicode"
import { isAscii, codeAt } from "std.ascii"
const s = "甲🙂Aé甲!"
print(s.length,s[1],s[2],s[3],s.slice(1,4),s.indexOf("Aé"))
print(s.indexOf("!"),s.indexOf(""),s.indexOf("🙂B"),"".indexOf(""))
print(s.slice(0,0),s.slice(6,6),"["+s+"]",s.slice(0,6)==s)
print("a"+"b" == "ab", "ab"!="ab",""=="")
for ch,i in s { print(i,ch) }
print(split(s,""),split(s,"甲"),split("a🙂🙂b🙂","🙂"),split("",""),split("",","))
print(split("aabababa","aba"))
print(replaceAll(s, "甲", "汉字"), replaceAll(s,"","|"), replaceAll("","","abc"))
print(replaceAll("aaaaa", "aa", "xy"), replaceAll("aa", "a", ""), replaceAll("", "1", "x"))
const n = -2147483648
print(String(n), String(true), String(false), String(null), String(0), String("汉"))
const list = [[12], [34, 56]]
print(`x=${n} 💡${s} ${list} ${false}`, String(list), list[1][0])
// Each part is converted in order, before a later call changes it.
let row: i32[] = [1]
fn grow(): i32 { row.push(row.length + 1); return row.length }
class Cell(v: i32)
const cell = Cell(1)
fn bumpCell(): i32 { cell.v = cell.v + 10; return cell.v }
const mk = (k: i32) => `${row} ${grow()} ${k}`
print(`${row} ${grow()} ${row}`, `${grow()} ${row}`, `${[row]} ${grow()}`)
print(`${cell} ${bumpCell()} ${cell}`, mk.call(9))
print(utf8Length(s), isAscii(s), isAscii("abc"), codeAt("abc",1))
for i in 0..utf8Length(s) {print(utf8ByteAt(s,i))}
'''
TICKETS = '''export let created = 0
fn next():i32 { created++; return created }
export class Ticket(label:string, id:i32=next(), costs:i64[]=[]) {
    add(v:i64=1) { costs.push(v);return this }
    total():i64 => costs[0] + id
    self() => this
}
export fn labelOf(t:Ticket) => t.label
'''
CLASS_LITERALS = '''import {Ticket as Pass, created, labelOf} from "./tickets"
let trace = 0
fn mark(n:i32) { trace=10*trace+n;return n }
const label = "京都"
const p:Pass = Pass { costs:[mark(3)], id:mark(1), label }
const alias = p.self()
alias.add(v:9)
print(trace, created, p==alias, p.total(), labelOf(alias), JSON.stringify(p))
print(Pass("大阪").id, created)
fn shadow(Pass:string) => Pass { label:Pass, id:7, costs:[] }
print(shadow("東京"))
const this = 9
fn read() => 4
class Local(this:i32=2, v:i32=this, n:i32=read()) {
    read() => v
    get() => this.this
    pick(x=this) => x
    copy() => Local { n, v, this:this.this }
    update(v:i32=5) {
        { let v=8; this.v += v }
        return read() + v
    }
}
const l = Local()
print(l, l.pick()==l, l.get(), l.copy()==l, this)
print(l.update(), l.v)
const tree = Node { children:[], value:1 }
class Node(value:i32, children:Node[])
tree.children.push(Node{value:2, children:[]})
print(tree)
class Empty
print(Empty {} == Empty {})
class Stump(xs:[Stump;0])
print(Stump {xs:[]})
class Line(start:Point, end:Point)
struct Point { x:i32, y:i32 }
const line = Line {end:Point{y:2,x:3},start:JSON.parse('{"x":1,"y":4}')}
print(line, JSON.has(line,"start"))
class Skipped(a=missing(), b=unknown, c=a)
print(Skipped{ c:3, b:null, a:1 })
class Lazy(n:i32=m, m:i32=3) {
    value(x=n, n=4) => x
    shadow() {
        if false { return n; let n=7 }
        return this.n
    }
}
const lazy = Lazy{m:4,n:2}
print(lazy.value(x:6), lazy.shadow())
'''
NAMED_METHODS = '''import {Box as First} from "./left"
import {make} from "./right"
let trace = 0
fn mark(n:i32):i32 { trace = trace * 10 + n; return n }
class Box(x:i32) {
    mix(a:i32, b:i32=mark(x), c:i32=mark(8)) {
        x = 100*a + 10*b + c
        return this
    }
    get()=>x
    project([a,b]:[i32;2], extra:i32=a+x, scale:i32=2):i32 => scale*(extra+b)
}
let selected = Box(4)
const first = selected
fn select():Box { mark(1); return selected }
fn replace():i32 { selected=Box(7); return mark(2) }
print(select().mix(c:replace(), a:mark(3)).get(), trace, first.x, selected.x)
print(selected.project([2,3],scale:3))
class Repeat {
    left(n:i32,x) => n == 0 ? x : this.right(x:x,n:n-1)
    right(n:i32,x) => this.left(x:x,n:n)
    down(n:i32, step:i32=1, acc:i32=0):i32 {
        if n == 0 { return acc }
        return this.down(n-step, acc:acc+step)
    }
}
const r=Repeat()
print(r.left(100000, "ok"), r.down(n:100000))
class A { run(x,y=5,z=10)=>[x,y,z] }
class B { run(z,x,y=null)=>[x,y,z] }
class C { run(unknown)=>unknown }
fn apply(o) => o.run(z:3,x:2)
print(apply(A()),apply(B()),A().run(1,z:null), B().run(x:1,z:2,y:4))
class Label { push(内容:string, 后缀:string="!")=>内容+后缀 }
print(Label().push(后缀:"？", 内容:"你好"))
const list:i32[]=[]
print(list.push(7),list.pop())
fn dispatch(o) => o.pack(y:8, x:1)
print(dispatch(First()),dispatch(make()))
class FloatBox {
    total(x:f64, offset:f64=0.5, y:f64=1):f64 => x + y + offset
}
print(FloatBox().total(y:4, x:1), FloatBox().total(2, offset:0.25))
class Packet { pair(a,b=3)=>[a,b] }
const pack = Packet()
print(pack.pair(b:pack.pair(a:7),a:pack.pair(b:null,a:false)))
'''
PATTERNS = '''import {score as calc} from "./scores"
const {user:{name:nick},values:[first,[second,third]]}={user:{name:"name"},values:[1,[2,3]]}
fn nested({left:[one,two]},sum=one+two) {print(nick,first,second,third,sum)}
nested({left:[4,5]})
let one=0
let two=0
try {[one,{key:[two]}]=[9,{key:[]}]}catch(e){print(e,one,two)}
for {row:[val,{}]},ix in [{row:[5,{}]}] {print(ix,val)}
({pair:[one,two]}={pair:[7,8]})
print(one,two)
let calls = 0
fn read() { calls++; return [calls, calls + 1, 9] }
let [a, b,] = read();
[a, b] = [b, a]
print(a, b, calls)
const [] = read();
[a, a] = [7, 8]
print(a, calls)
fn defaults({x: left, y, missing}, [n, m]: [i32; 2], sum:i32 = left + n, last = m + y) {
    n = "mutable"
    return [sum, last, missing, n]
}
print(defaults({x:4, y:5}, [6,7]), defaults({x:4, y:5}, [6,7], 2, null))
class Pair(a:i32, b:i32) {
    swap() { [a,b] = [b,a]; return this }
    sum([x,y]:[i32;2], extra:i32 = x + a, m:i32 = b) {
        let total = extra + y + m
        for a, b in [1,2] { total += a+b }
        return total + a + b
    }
}
const p = Pair(1,2)
print(p.swap().sum([4,5]), p.a, p.b)
const rows: [i32;2][] = [[1,2],[3,4],[5,6]]
for [a,b], i in rows {
    if i == 1 { continue }
    rows.push([8,9])
    a++
    i++
    print(a,b,i)
}
print(rows.length,a,b)
for {a:x, b}, i in [p] { b++; print(x,b,i,p.b) }
for {x, y:z} in [{x:1},{x:2,y:3}] {print(x,z)}
let tags:string[] = ["old"]
fn replace(xs:i32[] = []) {
    [xs,tags] = [[1],[]]
    xs.push(2)
    tags.push("new")
    return xs
}
print(replace(), tags)
{ let [a] = true ? [55] : [a]; print(a) }
print(calc({value: 2}, [3,4], factor: 5))
let trace = 0
fn stamp(v:i32):i32 { trace = trace * 10 + v; return v }
fn bind([x,y]:[i32;2], first:i32=stamp(x), second=stamp(y), last=stamp(6)) {
    print(first, second, last, trace)
}
bind([2,3], last:stamp(1), second:stamp(4))
bind([5,6], second:null)
class Named(left:i32 = 1, right:i32 = left + 1)
print(Named(right:4), Named(right:stamp(2),left:stamp(1)),trace)
fn loop([n,acc]:[i32;2], step:i32=1, add:i32=2):i32 {
    if n == 0 { return acc }
    return loop([n-step,acc+add], add:3)
}
print(loop([20000,0]))
'''
RECORDS = '''import {Point as P} from "./points"
import {split} from "std.string"
struct Row { points: P[], ids: [i64;2], label: string, active: bool }
struct Empty {}
let calls = 0
fn next():i32 { calls++; return calls }
fn first(xs: P[]):P => xs[0]
fn grid():[i32;2][] => [[1,2]]
const p = P { y: next(), x: next() }
const label = "路径"
const row = Row { label, points:[p], active:true, ids:[1,2] }
const alias = row.points
alias.push(P {x:4,y:6})
first(alias).x += 1
row.ids[0] = 2147483647
row.ids[0]++
const matrix = grid()
matrix.push([3,4])
matrix[0][1] = 5
print(p, row, calls, Empty {}, matrix)
print(JSON.stringify(row))
const parsed: [f64;2][] = JSON.parse("[[3,4.5]]")
parsed.push([5,6])
print(parsed, parsed.pop())
struct Node { value:i32, kids:Node[] }
fn tree(): Node => JSON.parse('{"kids":[{"value":1,"kids":[]}],"value":2}')
const root = tree()
root.kids[0].value++
print(root, JSON.stringify(root))
const ps: [P;0x1][] = JSON.parse('[[{"y":4,"x":3}]]')
print(first(JSON.parse('[{"x":8,"y":6}]')), ps)
const words = split("ab", "")
words.push("c")
print(words, words.pop())
const none:[i32;0]=[]
print(none)
'''
ARRAYS = '''let calls = 0
fn index(): i32 { calls++; return 0 }
fn mutate(xs: i32[]): i32 {
    xs[index()] += 2
    xs.push(45)
    return xs.length
}
const xs: i32[] = [10, 11, 12]
const alias = xs
print(xs, mutate(xs), alias == xs, xs.pop(), calls)
for item, i in xs {
    xs[i]++
    xs.push(item)
    print(item, i, xs.length)
}
print(xs, xs == [13, 12, 13, 12, 11, 12])
const empty: i32[] = []
print(empty, empty.length)
for i in 0..5000 { empty.push(i) }
print(empty[0], empty[1024], empty.pop(), empty.length)
const nested = [[1, 2], [3]]
nested[0][1] = -100
print(nested, [["a", "b"], ["c"]], [true, !true], "abc".length)
'''
CONTROL = '''import { mark as record } from "./labels"
let sum = 0
for value, index in 10..13 {
    switch (record(index)) {
        case record(0): sum += value; continue;
        default: sum += 100;
        case record(2): sum += value;
        case record(3): sum += 1; break;
    }
    for (let i = 0; i < 4; i++) {
        if (i == 1) continue;
        if (i == 3) break;
        sum += i
    }
}
let count = 0
do {
    count++
    if count == 1 { continue }
    sum += count
} while (count < 3)
print(sum, count)
'''
BOUNDARIES = r'''fn choose(flag: bool): string => flag ? "two words" : ""
print("", choose(false), choose(true), "line\nslash\\n\rend")
print(0, 0xffffffff, -2147483648, 2147483647, -7 % 3, ~0)
print(1 <= 2, 2 >= 3, -2 > -3, !false, true != false)
print("x" == "x", "x" == "y", null)
print()
'''
COLLECTION_IMPORT = 'import {Map,Set,Queue,Stack,Vector} from "std.collections"\n'
READ_IMPORT = 'import {readText as load} from "std.fs"\n'
PAIR_SOURCE = READ_IMPORT + 'const data,err=load("known.input",16)\n'
PROJECTION_OWNER = "returned borrow needs the same known owner type as its parameter"
PROJECTION_FIELD = "returned borrow requires an i32 element or a named i32 field"
CHECK_ERRORS = {
    "borrow-const-write": (
        "{const x=2;const p=&x;raw p[0]++}",
        "1:27: cannot write through read-only borrow of 'x' at 1:20"),
    "borrow-module-address": (
        "let x=1;const p=&x;print(raw p[0])",
        "1:17: a scoped borrow must be local; use a block { ... } or function"),
    "borrow-typed-address": (
        "{let x=1;const p:i32=&x;print(raw p[0])}",
        "1:22: a scoped borrow requires an inferred binding"),
    "borrow-pattern-store": (
        "{let x=4;const p=&x;[x]=[3];print(raw p[0])}",
        "1:22: borrow conflict: write conflicts with shared read borrow of 'x' at 1:18"),
    "borrow-pattern-array": (
        "{let [n]=[7];const p=&n;print(raw p[0])}",
        "1:22: unsupported borrow target"),
    "borrow-pattern-object": (
        "{const {value:n}={value:7};const p=&n;print(raw p[0])}",
        "1:36: unsupported borrow target"),
    "borrow-param-array": (
        "fn f([n]) {const p=&n;print(raw p[0])}",
        "1:20: unsupported borrow target"),
    "borrow-param-object": (
        "fn f({value:n}) {const p=&n;print(raw p[0])}",
        "1:26: unsupported borrow target"),
    "borrow-shadow-pattern-array": (
        "{let x=3;const p=&x;{const [p]=[6];print(raw p[0])}}",
        "1:46: raw access requires a scoped borrow"),
    "borrow-shadow-pattern-object": (
        "{let x=3;const p=&x;{const {v:p}={v:6};print(raw p[0])}}",
        "1:50: raw access requires a scoped borrow"),
    "borrow-aggregate-alias": (
        "{const a:i32[]=[1,2];const b=a;const p=&a[0];print(b);raw p[0]++}",
        "1:52: cannot prove aggregate read is disjoint from an exclusive element borrow"),
    "borrow-unknown-index": (
        "fn f(a:i32[],b) {const p=&a[0];print(b[1]);raw p[0]++}",
        "1:38: while an element is borrowed, access arrays through an i32[] or [i32; N] binding"),
    "borrow-unstable-index": (
        "let a:i32[]=[1]\nfn next(){a=[2];return 0}\n{const p=&a[next()];print(raw p[0])}",
        "3:13: capture the index separately before borrowing a mutable module array"),
    "borrow-alias-read": (
        "{const a:i32[]=[1,2];const b=a;const p=&a[0];print(b[0]);raw p[0]++}",
        "1:55: borrow conflict: element read conflicts with exclusive write borrow of 'a' at 1:40"),
    "borrow-pattern-owner": (
        "{let x=3;const p=&x;{const [x]=[8];print(raw p[0])}}",
        "1:46: cannot shadow 'x' when accessing its borrow at 1:18"),
    "borrow-field-update": (
        'import {Pair as A} from "./borrow-types"\n'
        'import {left} from "./borrow-api"\n'
        '{const a=A{x:1,y:2};const p=left(a);raw p[0]++;a.x+=raw p[0]}',
        "3:50: borrow conflict: field read for update conflicts with exclusive write borrow of 'a.x' at 3:29"),
    "borrow-whole-read": (
        'import {Pair as A} from "./borrow-types"\n'
        'import {left} from "./borrow-api"\n'
        '{const a=A{x:1,y:2};const p=left(a);raw p[0]++;print(a);raw p[0]++}',
        "3:54: cannot read a whole object while a field is exclusively borrowed"),
    "borrow-shadow-raw": (
        "{let x:i32=3;const p=&x;{const p=8;print(raw p[0])}}",
        "1:46: raw access requires a scoped borrow"),
    "borrow-pick-scalar": (
        "fn pick(a)=>&a[0]\n{let x:i32=5;const p=pick(x);print(raw p[0])}",
        "2:22: element borrow requires an i32[] or [i32; N] binding"),
    "borrow-direct-field": (
        'struct Label {x:string}\n{const a=Label{x:"text"};const p=&a.x;print(raw p[0])}',
        "2:34: field borrow requires an i32 field of a named struct binding"),
    "borrow-field-alias": (
        'import {Pair as A} from "./borrow-types"\n'
        'import {Pair as B} from "./borrow-types.jx"\n'
        'import {left,inc} from "./borrow-api"\n'
        '{const a=A{x:1,y:2};const b=a;const p=left(a);b.x++;inc(p)}',
        "4:49: borrow conflict: field write conflicts with exclusive write borrow of 'a.x' at 4:39"),
    "borrow-shadow-helper": (
        'import {inc} from "./borrow-api"\n'
        '{let x=1;const p=&x;{let inc=1;inc(p)}}',
        "2:36: scoped borrow 'p' cannot be rebound, copied or escape; use raw p[0]"),
    "borrow-twin-field": (
        'import {Pair as Row} from "./borrow-twin"\n'
        'import {left} from "./borrow-api"\n'
        '{const a=Row{x:1,y:2};const p=left(a)}',
        "3:36: " + PROJECTION_OWNER),
    "borrow-shadow-field": (
        'import {Pair} from "./borrow-types"\n'
        'import {Pair as Twin} from "./borrow-twin"\n'
        'import {left} from "./borrow-api"\n'
        '{const v=Pair{x:1,y:2};{const v=Twin{x:3,y:4};const p=left(v)}}',
        "4:60: " + PROJECTION_OWNER),
    "borrow-bad-field": (
        'import {Label} from "./borrow-types"\n'
        'export fn bad(a:Label)=>&a.x',
        "2:8: " + PROJECTION_FIELD),
    "borrow-missing-field": (
        'import {Pair} from "./borrow-types"\n'
        'export fn bad(a:Pair)=>&a.z',
        "2:8: " + PROJECTION_FIELD),
    "borrow-dynamic-fixed": (
        'import {point} from "./borrow-api"\n'
        '{const a:[i32;2]=[1,2];const p=point(a,0)}',
        "2:38: " + PROJECTION_OWNER),
    "borrow-fixed-dynamic": (
        'import {fixed} from "./borrow-api"\n'
        '{const a:i32[]=[1,2];const p=fixed(a)}',
        "2:36: " + PROJECTION_OWNER),
    "borrow-fixed-size": (
        'import {fixed} from "./borrow-api"\n'
        '{const a:[i32;3]=[1,2,3];const p=fixed(a)}',
        "2:40: " + PROJECTION_OWNER),
    "borrow-shadow-array": (
        'import {fixed} from "./borrow-api"\n'
        '{const a:[i32;2]=[1,2];{const a:i32[]=[1,2];const p=fixed(a)}}',
        "2:59: " + PROJECTION_OWNER),
    "borrow-call-point": (
        "fn touch(a:i32[]) {a.pop()}\n"
        "fn f(a:i32[]) {const p=&a[0];touch(a);print(raw p[0])}",
        "2:30: cannot prove call effects while 'a' is borrowed at 2:24"),
    "borrow-call-field": (
        "struct Box {value:i32}\nfn touch(a:Box) {a.value++}\n"
        "fn f(a:Box) {const p=&a.value;touch(a);print(raw p[0])}",
        "3:31: cannot prove call effects while 'a' is borrowed at 3:22"),
    "borrow-call-global": (
        "let x:i32=1\nfn touch() {x++}\n{const p=&x;touch();print(raw p[0])}",
        "3:13: cannot prove call effects while 'x' is borrowed at 3:10"),
    "borrow-conflict-args": (
        "fn add(p,q) {raw p[0]+=raw q[0]}\n{let x=1;const p=&x;add(p,p)}",
        "2:25: borrow conflict: the same loan cannot be both reader and writer arguments"),
    "borrow-reversed": (
        "fn reversed(a:i32[],lo:i32,hi:i32)=>&a[hi..lo]",
        "1:46: an address cannot escape; only a field or element of a caller parameter may be returned"),
    "borrow-return-owner": (
        "fn at(i:i32,a:i32[])=>&a[i]",
        "1:27: an address cannot escape; only a field or element of a caller parameter may be returned"),
    "borrow-write-value": (
        "fn add(p,n:i32){raw p[0]+=n}\n{let x=1;const p=&x;const y=add(p,4);print(y)}",
        "2:29: a writing borrow helper must be a standalone statement"),
    "borrow-import-point": (
        'import {at as item,add as bump} from "./borrow-ops"\n'
        '{const a:i32[]=[1,2];const p=item(a,0);print(a[0]);bump(p,1)}',
        "2:49: borrow conflict: element read conflicts with exclusive write borrow of 'a' at 2:30"),
    "borrow-import-resize": (
        'import {window as part,read} from "./borrow-ops"\n'
        '{const a:i32[]=[1,2];const p=part(a,0,2);a.push(3);print(read(p))}',
        "2:44: borrow conflict: array resize conflicts with shared read borrow of 'a' at 2:30"),
    "borrow-import-private": ('import {hidden} from "./borrow-ops"', "does not export"),
    "borrow-catch": (
        "{const a:i32[]=[1,2];const p=&a[0];try {a.push(7)} catch(e) {raw p[0]++}}",
        "1:36: cannot prove call effects while 'a' is borrowed at 1:30"),
    "borrow-select-push": (
        "{const a:i32[]=[1,2];const p=&a[0];(true?a:a).push(7);print(raw p[0])}",
        "1:36: while an element is borrowed, access arrays through an i32[] or [i32; N] binding"),
    "borrow-index-pop": (
        "{const a:i32[]=[1,2];const p=&a[0];[a][0].pop();print(raw p[0])}",
        "1:41: while an element is borrowed, access arrays through an i32[] or [i32; N] binding"),
    "borrow-shadow": (
        "{const a:i32[]=[1,2];const p=&a[0];{const a:i32[]=[9];print(raw p[0])}}",
        "1:65: cannot shadow 'a' when accessing its borrow at 1:30"),
    "borrow-push": ("{const a:i32[]=[1,2];const p=&a[0];a.push(7);print(raw p[0])}",
                    "1:38: borrow conflict: array resize conflicts with shared read borrow of 'a' at 1:30"),
    "borrow-alias-pop": ("{const a:i32[]=[1,2];const b=a;const p=&a[1..1];b.pop();print(p.length)}",
                         "1:51: borrow conflict: array resize conflicts with shared read borrow of 'a' at 1:40"),
    "borrow-loop-push": (
        "{const a:i32[]=[1,2];const p=&a[0..2];for i in 0..2 {print(raw p[i]);a.push(9);continue}}",
        "1:72: borrow conflict: array resize conflicts with shared read borrow of 'a' at 1:30"),
    "borrow-loop-pop": (
        "{const a:i32[]=[1,2];const p=&a[0];for i in 0..2 {raw p[0]++;if i==0 {a.pop()}}}",
        "1:73: borrow conflict: array resize conflicts with exclusive write borrow of 'a' at 1:30"),
    "borrow-loop-reborrow": (
        "{const a:i32[]=[1,2];const p=&a[0];for i in 0..2 {print(raw p[0]);const q=&a[0];raw q[0]++}}",
        "1:75: borrow conflict: element write conflicts with shared read borrow of 'a' at 1:30"),
    "borrow-ordinary-write": ("{const a:i32[]=[1,2,3];const p=&a[0..2];a[1]=9;print(raw p[0])}",
                              "borrow conflict"),
    "borrow-points": ("{const a:i32[]=[1,2,3];const p=&a[1];const q=&a[1];raw p[0]+=raw q[0]}",
                      "borrow conflict"),
    "borrow-point-range": ("{const a:i32[]=[1,2,3];const p=&a[1];const q=&a[0..2];raw p[0]+=raw q[0]}",
                           "borrow conflict"),
    "os-arity": ('import {currentDir} from "std.os"\nconst path,e=currentDir(1)', "currentDir expects no arguments"),
    "os-drop": ('import {runProcess as launch} from "std.os"\nconst code,_=launch("/bin/true",[])\nprint(code)',
                "unchecked result 'code'"),
    "os-unpaired": ('import {getEnv} from "std.os"\nprint(getEnv("SAMPLE"))', "getEnv requires const value, err"),
    "path-named": ('import {joinPath} from "std.path"\nconst p,e=joinPath(base:"a",part:"b")',
                   "joinPath does not accept named arguments"),
    "dir-unchecked": ('import {readDir} from "std.fs"\nconst names,e=readDir(".",16)\nprint(names)',
                      "unchecked result 'names'"),
    "lib-missing": (COLLECTION_IMPORT + "Map()", "expects two type arguments"),
    "lib-map-one": (COLLECTION_IMPORT + "Map<i32>()", "expects two type arguments"),
    "lib-stack-two": (COLLECTION_IMPORT + "Stack<bool,string>()", "expects one type argument"),
    "lib-key": (COLLECTION_IMPORT + "Map<f64,i32>()", "collection keys must be"),
    "lib-set": (COLLECTION_IMPORT + "Set<f64>()", "collection keys must be"),
    "lib-type": (COLLECTION_IMPORT + "Queue<Row>()", "unsupported collection type argument"),
    "lib-args": (COLLECTION_IMPORT + "Vector<i32>(1)", "expects no constructor arguments"),
    "lib-wrong": (COLLECTION_IMPORT + "const m:Map<string,bool> = Map<i32,bool>()", "expected matching struct type"),
    "lib-unknown": ('import {Heap} from "std.collections"', "does not export"),
    "pair-capture": (READ_IMPORT + "interface Read {call():string}\nfn f():Read {const x,e=load('a',1);"
                     "if e!=null {return fn Read()=>''};return fn Read()=>x}", "destructured bindings cannot be captured"),
    "error-capture": (READ_IMPORT + "interface Read {call():string}\nfn f():Read {const x,e=load('a',1);"
                      "if e!=null {return fn Read()=>e};return fn Read()=>''}", "destructured bindings cannot be captured"),
    "pair-array": ("const x,err=[1,2]", "a fallible binding requires a call"),
    "pair-user": ("fn fake()=>[1,2]\nconst x,err=fake()", "a fallible binding requires a call"),
    "pair-argc": (READ_IMPORT + "const data,err=load('file')", "readText expects two arguments"),
    "pair-named": (READ_IMPORT + "const d,e=load(path:'file',limit:1)", "readText does not accept named arguments"),
    "pair-export": (READ_IMPORT + "export const d,e=load('a',1)", "cannot export a fallible binding"),
    "pair-drop": (READ_IMPORT + "const data,_=load('a',1)\nprint(data)", "unchecked result 'data'"),
    "pair-exit": ('import {setExitCode as stop} from "std.process"\nprint(stop(1))', "can only be used as a statement"),
    **{f"unchecked-{i}": (PAIR_SOURCE + use, "unchecked result 'data'") for i, use in enumerate([
        "print(data)", "if err!=null {print(err)};print(data)", "if err!=null {print(data)}",
        "{const other,err=load('b',1);if err==null {print(data)}}",
        "if err==null {const data,other=load('b',1);print(data)}",
        "fn get():string=>data\nif err==null {print(get())}",
        "class Base(x:string)\nclass Child:Base(data)",
        "print(null!=err ? data : 'bad')", "defer print(data)",
        "while err==null {break}\nprint(data)",
        "if err==null {print(data)} else {print(data)}",
        "if err==null {print(data)}\nprint(data)",
    ])},
}
CLASS_ERRORS = {
    "generic-empty": ("class Stack<T>(items:T[])\nStack([])", "cannot infer type parameter 'T'"),
    "generic-mixed": ('class Stack<T>(items:T[])\nStack([1,"bad"])', "2:10: conflicting types for 'T'"),
    "generic-conflict": ('class Stack<T>(items:T[])\nStack<i32>(["x"])', "2:13: conflicting types for 'T'"),
    "generic-arity": ("class Stack<T>(items:T[])\nStack<i32,string>([])", "expects exactly one type argument"),
    "generic-empty-angle": ("class Stack<T>(items:T[])\nStack<>([])", "expects exactly one type argument"),
    "generic-missing": ("class Box<T>(x:T)\nconst a:Box=Box(1)", "expects exactly one type argument"),
    "generic-unsupported": ("class Box<T>(x:T)\nBox<Other>(1)", "unsupported type argument 'Other'"),
    "generic-different": ("class Box<T>(v:T)\nprint(42)\nconst a: Box<int32> = Box(true)",
                          "3:23: expected matching struct type 'Box<i32>', got 'Box<bool>'"),
    "generic-shadow": ("class Box<T>(x:T)\nfn f(Box:i32)=>Box(1)", "shadows generic class 'Box'"),
    "generic-shadow-member": ("class Box<T>(x:T)\nclass Other {Box(x)=>x; f()=>Box(1)}",
                              "shadows generic class 'Box'"),
    "generic-export": ("export class Box<T>(x:T)", "generic classes cannot be exported"),
    "generic-param": ("class Box<i32>(x:i32)", "invalid type parameter"),
    "generic-parent": ("class A\nclass Box<T>(x:T):A", "do not support inheritance or composition"),
    "generic-part": ("class A\nclass Box<T>(x:T,...A)", "do not support inheritance or composition"),
    "generic-nested": ("class A<T>(value:T)\nclass B<T>(value:A<T>)", "nested generic classes"),
    "generic-shadow-inner": (STEP + "class Box<T>(x:T)\nconst f=fn Step(n){const Box=42;return Box(1).x}",
                             "shadows generic class 'Box'"),
    "lambda-nested": ("const f=x=>{const k=x;return y=>{k=y;return k}}", "cannot assign to const 'k'"),
    "lambda-duplicate": ("const f=(a,a)=>a", "duplicate parameter"),
    "lambda-missing": ("const f=x=>{if x>0{return x}}", "lambda must return on all paths"),
    "lambda-default": ("const f=(a=1)=>a", "simple required names"),
    "lambda-empty": ("const f=()=>", "expected expression"),
    "lambda-newline": ("const f=(x)\n=>x", "expected expression"),
    "lambda-break": ("while false {const f=x=>{break;return x}}", "break outside"),
    "lambda-class": ("class C { get()=>x=>x }", "class bodies"),
    "closure-interface": ("const f=fn Missing(n)=>n", "single 'call' method"),
    "closure-arg": (STEP + "const f=fn Step(n:bool)=>1", "interface signature mismatch"),
    "closure-result": (STEP + "const f=fn Step(n)=>false", "interface signature mismatch"),
    "closure-missing": (STEP + "const f=fn Step(n){if n>0 {return n}}", "interface signature mismatch"),
    "closure-default": (STEP + "fn f(x:Step=fn Step(n)=>n)=>x(1)", "closures are not supported in parameter defaults"),
    "closure-shadow": (STEP + "fn bad():Step {const k=1;return fn Step(n){k=n;return k}}", "cannot assign to const 'k'"),
    "closure-pattern": (STEP + "fn bad():Step {let [k]=[1];return fn Step(n)=>n+k}", "destructured bindings cannot be captured"),
    "closure-pattern-default": ("{const [a,b=x=>x+a]=[2];print(b.call(5))}",
                                "destructured bindings cannot be captured"),
    "closure-nested": (STEP + "const f=fn Step(n)=>fn Step(n)=>n", "cannot be nested"),
    "closure-class": (STEP + "class C {get():Step=>fn Step(n)=>n}", "class bodies"),
    "closure-optional": (STEP + "const f=fn Step(n=1)=>n", "simple required names"),
    "closure-ref": (STEP + "const f=fn Step from missing", "expected a local function matching"),
    "closure-bad-ref": (STEP + "fn x(n:bool):i32=>1\nconst f=fn Step from x", "expected a local function matching"),
    "closure-break": (STEP + "while false {const f=fn Step(n){break;return n}}", "break outside"),
    "closure-assign": (STEP + "fn bad(x:i32):Step {const f=fn Step(n)=>x+n;[x]=[1];return f}",
                       "destructuring assignment to a captured variable"),
    "part-unknown": ("class Box(...Missing)", "not a component class"),
    "part-type": ("interface I {} class Box(...I)", "not a component class"),
    "part-cycle": ("class A(...B)\nclass B:A", "composition cycle"),
    "part-deep": ("class C0\n" + "".join(f"class C{i}(...C{i-1})\n" for i in range(1, 65)),
                  "composition depth exceeds 64 classes"),
    "part-required": ("class T(x:i32)\nclass A(...T)", "missing required argument 'x'"),
    "part-key": ("class T\nclass A(...T(x:1))", "unknown argument 'x'"),
    "part-later": ("class T(x:i32)\nclass A(...T(x+1),x:i32)", "later parameter 'x'"),
    "part-repeat": ("class T\nclass A(...T,...T as b)", "requires distinct aliases"),
    "part-origin": ('import {Bundle as A,Bundle as B} from "./parts"\nclass C(...A,...B)',
                    "requires distinct aliases"),
    "part-alias": ("class T\nclass A(...T as x,...T as x)", "duplicate component name"),
    "part-field": ("class T\nclass A(x:i32,...T as x)", "conflicts with a member"),
    "part-conflict": ("class T {f()=>1} class A(...T as a,...T as b)", "component method conflict"),
    "part-parent": ("class T {f()=>1} class U {f()=>2} class A(...T):U", "component method conflict"),
    "part-rebind": ("class T\nclass A(...T as t){f(){t=T()}}", "cannot assign to component"),
    "part-this": ("class T\nclass A(...T as t){f(){this.t=T()}}", "cannot assign to component"),
    "part-contract": ("class T {f()=>1} interface I {f():string} class A(...T):I",
                      "interface signature mismatch"),
    "part-literal": ("class T\nclass A(...T)\nclass B:A\nfn f(x=B {})=>x\nf(1)", "requires constructor call"),
    "cleanup-method": ("class C {f()=>1;g(){defer f()}}", "defer requires a direct function call"),
    "cleanup-named": ("fn f(x)=>x\ndefer f(x:1)", "defer requires"),
    "cleanup-pair": ('import {writeStdout as put} from "std.io"\ndefer put("x")',
                     "writeStdout requires const value, err"),
    "cleanup-member": ("const a:i32[]=[];errdefer a.pop()", "defer requires"),
    "contract-missing": ("interface I {f():i32} class A(f:i32):I", "missing method 'f'"),
    "contract-result": ("interface I {f():i32} class A:I {f()=>false}", "interface signature mismatch"),
    "contract-type": ("interface I {f(x:i32):i32} class A:I {f(x:bool)=>1}", "interface signature mismatch"),
    "contract-name": ("interface I {f(x:i32):i32} class A:I {f(y)=>y}", "interface signature mismatch"),
    "contract-default": ("interface I {f(x:i32):i32} class A:I {f(x=2)=>x}", "interface signature mismatch"),
    "contract-inherited": ("interface I {f():i32} class B {f(){if true {return 1}}} class A:B,I",
                           "interface signature mismatch"),
    "contract-conflict": ("interface I {f():i32} interface J {f():string} class A:I,J {f()=>1}",
                          "incompatible interface signatures"),
    "contract-duplicate": ("interface I {} class A:I,I", "duplicate interface"),
    "contract-alias": ('import {View as A, View as B} from "./contract"\nclass C:A,B', "duplicate interface"),
    "contract-ctor": ("interface I {} class A:I()", "has no constructor"),
    "contract-call": ("interface I {}\nprint(I())", "cannot construct interface"),
    "contract-literal": ("interface I {}\nprint(I {})", "cannot construct interface"),
    "contract-unknown": ("interface I {f():Missing}", "unknown type 'Missing'"),
    "contract-override": ("interface I {} class A:I {override f()=>1}", "requires a parent class"),
    "contract-two-bases": ("class A\nclass B\nclass C:A,B", "only one parent class"),
    "parent-cycle": ("class A:B\nclass B:C\nclass C:A", "inheritance cycle"),
    "parent-depth": ("class C0\n" + "".join(f"class C{i}:C{i-1}\n" for i in range(1, 65)),
                     "inheritance depth exceeds 64 classes"),
    "parent-missing": ("class B:Missing", "not a parent class"),
    "parent-struct": ("struct A{}\nclass B:A", "not a parent class"),
    "parent-dup": ("class A(a:i32)\nclass B(a:i32):A(3)", "duplicate inherited field 'a'"),
    "parent-forward": ("class A(a:i32)\nclass B(a:string):A(a)", "incompatible forwarded field"),
    "parent-empty": ("class A(a:i32)\nclass B:A()", "missing required argument 'a'"),
    "parent-named": ("class A(a:i32)\nclass B:A(other:1)", "unknown argument 'other'"),
    "parent-field": ("class A(x:i32)\nclass B:A { x()=>1 }", "conflicts with an inherited field"),
    "parent-method": ("class A { x()=>1 }\nclass B(x:i32):A", "conflicts with an inherited method"),
    "override-missing": ("class A\nclass B:A {override x()=>0}", "cannot override 'x'"),
    "override-type": ("class A {f(x:i32)=>x}\nclass B:A {f(x:string)=>x}", "override signature mismatch"),
    "override-default": ("class A {f(x=1)=>x}\nclass B:A {f(x)=>x}", "override signature mismatch"),
    "override-result": ("class A {f():i32=>1}\nclass B:A {f()=>false}", "override signature mismatch"),
    "override-flow": ("class A {f():i32=>1}\nclass B:A {f(){if true {return 1}}}", "override signature mismatch"),
    "super-absent": ("class B { f()=>super.f() }", "requires a parent class"),
    "super-skipped": ("class A\nclass B:A {f(x=super.bad())=>x}\nB().f(1)", "unknown parent method 'bad'"),
    "literal-missing": ("class C(x:i32=1,y:i32=x)\nC{x:7}", "missing field 'y' in struct 'C'"),
    "literal-method": ("class C(x){f()=>x}\nC{x:1,f:2}", "unknown field 'f' in struct 'C'"),
    "literal-duplicate": ("class C(x)\nC{x:1,x:2}", "duplicate field 'x'"),
    "literal-name": ("const A=1;print(A{x:1})", "unknown struct 'A'"),
    "collision": ("class C(x) { x() {} }", "1:14: method 'x' conflicts with a field"),
    "collision-method": ("class C { f(){} f(){} }", "duplicate method 'f'"),
    "method-read": ("let x=7; class C { x()=>2; read()=>x }", "method 'x' must be called"),
    "method-write": ("let x=7; class C { x()=>2; inc(){ x++ } }", "cannot assign to method 'x'"),
    "method-unpack": ("class C { x()=>2; inc(){ [x]=[9] } }", "cannot assign to method 'x'"),
    "call-field": ("fn x()=>1; class C(x:i32) { read()=>x() }", "field 'x' is not callable"),
    "this-param": ("class C { m(this) {} }", "1:13: cannot declare 'this'"),
    "this-alias": ("class C { m({key: this}) {} }", "1:19: cannot declare 'this'"),
    "this-local": ("class C { m() { let this=1 } }", "cannot declare 'this'"),
    "this-pattern": ("class C { m() { let [this] = []; } }", "1:22: cannot declare 'this'"),
    "this-index": ("class C { m() { for x, this in [] {} } }", "1:24: cannot declare 'this'"),
    "this-for": ("class C { m() { for (let this=0;false;){} } }", "cannot declare 'this'"),
    "this-write": ("class C { m() { this += 1 } }", "1:17: cannot rebind 'this'"),
    "this-unpack": ("class C { m() { ({key: this} = o) } }", "1:24: cannot rebind 'this'"),
    "this-call": ("class C { m() => this() }", "1:18: 'this' is not callable"),
    "self-cycle": ("class Link(next:Link)", "class 'Link' has a required field cycle"),
    "pair-cycle": ("class A(xs:[[B;2];1])\nstruct B {a:A}", "class 'A' has a required field cycle"),
    "struct-cycle": ("struct P { xs:[P;1] }", "struct 'P' has a required field cycle"),
    "step-decl": ("for (let i=0;i<3;let x=1) {}", "reserved name 'let'"),
    "import-write": ('import {min} from "std.math"\nmin = 2', "2:1: cannot assign to read-only import 'min'"),
    "module-const-write": ("const c = 1\nc = 2", "2:1: cannot assign to const 'c'"),
    "collection-name": ('import {Map} from "std.collections"\nprint(Map)', "2:7: 'Map' expects two type arguments"),
    "name-order-module": ("fn f() => aa()\nbb()",
        "2:1: unknown function 'bb'"),
    "name-order-method": ("class C { m() => aa() }\nbb()",
        "2:1: unknown function 'bb'"),
    "name-order-closure": ("const k = () => aa()\nbb()",
        "2:1: unknown function 'bb'"),
    "name-order-arguments": ("print(make(q))",
        "1:12: unknown variable 'q'"),
    "name-order-fallible": ("show(1)\nconst data, err = readText(\"x\", 1)",
        "2:19: a fallible binding requires a call to std.fs.readText or another paired standard function"),
    "diag-assign-index": ("let a = [0]; [a[0]] = [1]",
        "1:14: invalid assignment target"),
    "diag-assign-literal": ("let a = 0; [a, 1] = [1, 2]",
        "1:12: invalid assignment target"),
    "diag-lib-args-name": (COLLECTION_IMPORT + "Map<i32,i32>([])",
        "2:1: 'Map<i32,i32>' expects no constructor arguments"),
    "diag-lib-type-hint": (COLLECTION_IMPORT + "class User\nQueue<User>()",
        "3:7: unsupported collection type argument 'User'; expected i32, i64, f64, bool or string"),
    "diag-generic-hint": ("class Stack<T>(items:T[])\nprint(42)\nStack([])",
        "3:1: cannot infer type parameter 'T' for 'Stack'; specify a type argument"),
    "class-inherit-cycle": ("class B : B",
        "1:11: inheritance cycle involving 'B'"),
    "class-compose-cycle": ("class X(...Y)\nclass Y(...Z)\nclass Z(...X)",
        "3:9: composition cycle involving 'X'"),
    "class-iface-missing": ("interface I { f():i32 }\nclass C : I",
        "2:11: class 'C' is missing method 'f' required by interface 'I'"),
    "class-iface-inherited": ("interface I { get(ok:bool):i32 }\nclass Base { get(ok:bool) { if ok { return 1 }; return } }\nclass C : Base,I",
        "3:16: interface signature mismatch for method 'get' in 'I'"),
    "class-iface-incompatible": ("interface I { f():i32 }\ninterface J { f():string }\nclass C : I,J { f()=>1 }",
        "3:13: incompatible interface signatures for method 'f' in 'I' and 'J'"),
    "class-iface-method": ("interface I { f():i32 }\nclass C : I { f():string => \"x\" }",
        "2:15: interface signature mismatch for method 'f' in 'I'"),
    "class-part-hint": ("class T {f()=>1}\nclass A(...T as a,...T as b)",
        "2:19: component method conflict for 'f'; define it explicitly on the outer class"),
    "class-part-later": ("class T(x:i32)\nclass X(...T(x) as m,x:i32)",
        "2:9: component 'm' cannot use later parameter 'x'"),
    "class-part-binding": ("class T { f()=>1 }\nclass X(...T as motor) { swap(){this.motor=T()} }",
        "2:38: cannot assign to component binding 'motor'"),
    "class-overload-symbol": ("class A {operator <(n)=>true}",
        "1:19: cannot overload '<'; expected + - * / %"),
    "class-generic-member-call": ("class Box<T>(v:T)\nclass Other() { get() => Box(1)\nBox(n:i32):i32 => n }",
        "2:26: member shadows generic class 'Box'"),
    "class-generic-part": ("class Box<T>(v:T)\nclass T2 { f()=>1 }\nclass Other(...T2 as Box) { g() => 1 }",
        "3:13: binding shadows generic class 'Box'"),
    "kernel-arity": ('import {slot,startMap} from "std.task"\nconst q=slot()\nparallel {startMap(q)}',
                     "3:11: startMap expects two arguments"),
    "kernel-named": ('import {slot,startMap} from "std.task"\nfn f(x:i32):i32=>x\nconst q=slot()\nparallel {startMap(q,program:f)}',
                     "4:11: startMap does not accept named arguments"),
    "kernel-plan-arity": ('import {buffer} from "std.resource"\nimport {planWriteMap} from "std.task"\nfn f(x:i32):i32=>x\n'
                          'const b=buffer(2)\nparallel all {planWriteMap(b,0,f)}', "5:15: planWriteMap expects four arguments"),
    "kernel-order": ('import {slot,startMap} from "std.task"\nfn g(x:i32):i32=>x\nfn f(x:i32):i32=>g()\nconst q=slot()\n'
                     'parallel {startMap(q,f)}', "5:22: startMap requires a named, closed fn(i32): i32 with scalar constants, branches and closed calls only (at most 64 nodes and 8 call levels)"),
    "kernel-local": ('import {slot,startMap} from "std.task"\nfn f(x:i32):i32=>x\n'
                     'fn run(f) { const q=slot(); parallel {startMap(q,f)} }\nrun(1)', "3:50: startMap requires a named, closed fn(i32): i32 with scalar constants, branches and closed calls only (at most 64 nodes and 8 call levels)"),
    "local-call": ("fn f() { let h = 1; return h(2) }\nf()", "1:28: 'h' is not callable"),
    "local-const-call": ("fn f() { const h = 1; return h(2) }\nf()", "1:30: 'h' is not callable"),
    "operator-pair": ("class A { operator +(a, b) => 1 }", "1:20: operator requires exactly one required parameter"),
    "operator-none": ("class A { operator +() => 1 }", "1:20: operator requires exactly one required parameter"),
    "operator-default": ("class A { operator +(a = 1) => 1 }", "1:20: operator requires exactly one required parameter"),
    "operator-rest": ("class A { operator +(...a) => 1 }", "1:20: rest parameters require a free function"),
    "method-rest": ("class A { m(a, ...b) => 1 }", "1:11: rest parameters require a free function"),
    "operator-null": ("class A { operator +(a) => null }", "1:20: operator must return a value on every path"),
    "operator-bare": ("class A { operator +(a) { if a { return } return 1 } }",
                      "1:20: operator must return a value on every path"),
    "operator-partial": ("class A { operator +(a) { if a { return 1 } } }",
                         "1:20: operator must return a value on every path"),
    "operator-typed": ("class A { operator +(a): i32 { if a { return 1 } } }",
                       "1:20: typed function must return on all paths"),
    "std-unknown": ('import {sqrt} from "std.math.jx"\nprint(sqrt(4))', "1:1: unknown standard module 'std.math.jx'"),
    "default-unbound": ("struct P { x: i32 }\nfn f(b, x = b ? g(P {}) : 7, g = 1) => x\nprint(f(false))",
                        "2:19: missing field 'x' in struct 'P'"),
}
ERRORS = {
    **CLASS_ERRORS,
    **CHECK_ERRORS,
    "std-vm-only": ('import {info} from "std.log"\ninfo("x")', "1:1: std.log requires the VM"),
    "regex-arity": ('import {test as matches} from "std.regex"\nmatches("x")', "test expects two arguments"),
    "numeric-arity": ('import {matmul as product} from "std.numeric"\nproduct([])', "matmul expects five arguments"),
    "numeric-named": ('import {sum as total} from "std.numeric"\ntotal(x:[1])', "sum does not accept named arguments"),
    "tui-arity": ('import {wireframe as mesh} from "std.tui"\nmesh([],[],0,0,10)', "wireframe expects six arguments"),
    "tui-named": ('import {gauge as meter} from "std.tui"\nmeter(x:1,w:10)', "gauge does not accept named arguments"),
    "tui-read": ('import {readEvent as read} from "std.tui"\nread()', "readEvent expects one argument"),
    "tui-open": ('import {openScreen as open} from "std.tui"\nopen()', "openScreen expects one argument"),
    "deep-arity": ('import {deepEqual as same} from "std.compare"\nsame(1)', "deepEqual expects two arguments"),
    "clock-arity": ('import {unixMillis as now} from "std.time"\nnow(1)', "unixMillis expects no arguments"),
    "random-arity": ('import {secureI32 as draw} from "std.random"\ndraw(1)', "secureI32 expects no arguments"),
    "bytes-private": ('import {find} from "std.bytes"', "1:9: module 'std.bytes' does not export 'find'"),
    "find-arity": ('import {find as locate} from "std.string"\nlocate("x")', "find expects two arguments"),
    "unsigned-named": ("print(u32(x:1))", "u32 does not accept named arguments"),
    "math-named": ('import {abs as mag} from "std.math"\nmag(x:1)', "abs does not accept named arguments"),
    "math-arity": ('import {atan2 as angle} from "std.math"\nangle(1)', "atan2 expects two arguments"),
    "math-bounds": ('import {clamp as limit} from "std.math"\nlimit(1,2)', "clamp expects three arguments"),
    "try-missing": ("try {print(1)}", "expected 'catch'"),
    "catch-missing": ("try {} catch () {}", "expected identifier"),
    "catch-body": ("try {} catch (err) print(err)", "expected '{'"),
    "catch-receiver": ("try {} catch (this) {}", "invalid catch binding"),
    "catch-duplicate": ("try {} catch (e) {let e=1}", "'e' is already defined"),
    "catch-write": ("try {} catch (e) {e=1}", "cannot assign to const 'e'"),
    "catch-leak": ("try {} catch (err) {}\nprint(err)", "unknown variable 'err'"),
    "try-leak": ("try {const data=1} catch (e) {print(data)}", "unknown variable 'data'"),
    "throw-empty": ("throw;", "throw needs an expression on the same line"),
    "throw-line": ("throw\n'late'", "throw needs an expression on the same line"),
    "catch-return": ("fn f():i32 {try {return 1} catch(e) {print(e)}}", "typed function must return on all paths"),
    "try-proof": ("import {readText} from \"std.fs\"\nconst x,e=readText(\"x\",10)\ntry {if e!=null {throw e}} catch(err) {print(err)}\nprint(x)", "unchecked result 'x'"),
    "method-repeat": ("class C { f(a)=>a }\nC().f(a:1,a:2)", "duplicate argument 'a'"),
    "pattern-nested-duplicate": ("fn f([x,{y:[x]}])=>x", "duplicate parameter 'x'"),
    "pattern-too-deep": ("let " + "[" * 65 + "x" + "]" * 65 + "=null", "pattern nesting limit exceeded"),
    "pattern-duplicate": ("fn f([a], {x:a})=>a", "duplicate parameter 'a'"),
    "pattern-arg": ("fn f([x], x)=>x", "duplicate parameter 'x'"),
    "pattern-default": ("fn f([x]=[1])=>x", "destructured parameters must be required"),
    "pattern-class": ("class C([a])", "expected identifier"),
    "pattern-local": ("fn f([x]) {let x=1}", "'x' is already defined"),
    "pattern-index": ("for {x:y},y in [] {}", "'y' is already defined"),
    "pattern-loop": ("for [x] in [] {let x=1}", "'x' is already defined"),
    "pattern-const": ("const [x]=[1];[x]=[2]", "1:16: cannot assign to const 'x'"),
    "pattern-leak": ("for [x] in [[1]] {} print(x)", "unknown variable 'x'"),
    "pattern-header": ("for (let [x]=[1];false;) {}", "expected identifier"),
    "pattern-annotation": ("let [x]:i32[]=[1]", "expected '='"),
    "named-pos": ("fn f([x],y=2)=>x\nf(y:2)", "missing required positional argument 1"),
    "named-unknown": ("fn f([x])=>x\nf(x:2)", "unknown argument 'x'"),
    "named-duplicate": ("fn f(x,y=1)=>x\nf(2,x:3)", "duplicate argument 'x'"),
    "named-required": ("fn f(x,y=1)=>x\nf(y:3)", "missing required argument 'x'"),
    "missing-field": ("struct P{x:i32}\nprint(P{})", "missing field 'x'"),
    "extra-field": ("struct P{}\nprint(P{x:3})", "unknown field 'x'"),
    "repeat-field": ("struct P{x:i32}\nprint(P{x:1,x:2})", "duplicate field 'x'"),
    "field-type": ("struct S{xs:Missing[]}", "unknown type 'Missing'"),
    "record-call": ("struct P{x:i32}\nprint(P(1))", "expected a callable"),
    "duplicate-key": ("const x={a:1,a:2}", "duplicate field 'a'"),
    "long-max": ("print(9223372036854775808)", "integer literal outside i64 range"),
    "long-min": ("print(-9223372036854775809)", "integer literal outside i64 range"),
    "parse-arity": ("print(JSON.parse())", "1:12: JSON.parse expects one string"),
    "parse-alias": ('import {parse as read} from "std.json"\nread(1,2)', "2:1: 'read' expects 1 argument, got 2"),
    "json-arity": ("print(JSON.stringify())", "1:12: JSON.stringify expects one value"),
    "json-alias": ('import {stringify as enc} from "std.json"\nenc(1,2)', "2:1: 'enc' expects 1 argument, got 2"),
    "has-arity": ("print(JSON.has({}))", "1:12: JSON.has expects an object and a string key"),
    "frozen": ("const x=1; ({x}={x:2})", "1:14: cannot assign to const 'x'"),
    "removed": ("print(undefined)", "'undefined' was removed, use null"),
    "syntax": ("fn broken() {", "expected '}'"),
    "unicode": ("const 名 = 1\r\nprint(1__2)", "2:8: numeric separator"),
    "digit": ("const n = 0b102", "invalid digit '2'"),
    "name": ("print(noSuchName)", "unknown variable 'noSuchName'"),
    "call-name": ("print(missing(1))", "unknown function 'missing'"),
    "nullable-name": ("fn f(n:?i32):i32 => n+1\nprint(f(1))", "nullable 'n' requires a null check or ?? fallback"),
    "json-class": ('class C(n:i32)\nconst x:C=JSON.parse("{}")', "JSON.parse requires a plain struct target"),
    "const": ("const a = 1\na++", "2:1: cannot assign to const 'a'"),
    "type": ("const x: Missing = 1", "unknown type 'Missing'"),
    "arity": ("fn f(x) => x\nf()", "2:1: 'f' expects 1 argument, got 0"),
    "arity-range": ("fn f(x, y = 1) => x\nf(1,2,3)", "2:1: 'f' expects 1 to 2 arguments, got 3"),
    "library-arity": ('import {buffer} from "std.resource"\nbuffer()', "2:1: buffer expects one argument"),
    "task-arity": ('import {slot as make} from "std.task"\nmake(1)', "2:1: slot expects no arguments"),
    "conversion-arity": ("print(String(1, 2))", "1:7: String expects one argument"),
    "conversion-named": ("print(i32(x: 1))", "1:7: i32 does not accept named arguments"),
    "scope": ("if true { const x = 1 }\nprint(x)", "unknown variable 'x'"),
    "private": ('import {hidden} from "./fixture"', "fixture.jx' does not export 'hidden'"),
    "absent": ('import {bad} from "./missing"', "/./missing.jx): No such file or directory (os error 2)"),
    "cycle": ('import {bad} from "./dir/../cycle"', "circular import detected: /"),
    "import-bare": ('import {bad} from "dep"', "1:1: import path 'dep' must start with './' or '../'"),
    "import-extension": ('import {bad} from "./legacy.js"',
                         "1:1: import path './legacy.js' must use the .jx extension or explicitly name a .proto file"),
    "import-directory": ('import {bad} from "./dir/"', "1:1: import path './dir/' must name a .jx file"),
}
EXTRA = '''import {Counter as C, bump} from "./fixture"
import {get} from "./fixture.jx"
const bank = C(4)
const data: i32[] = [7, 11]
data[bump()] += bank.next()
for i in 0..5 {
    if i == 1 { continue }
    if i == 4 { break }
    let j = 0
    while j < 2 { j++; if j == 1 { continue }; data[1]++ }
}
print(data, get(), bank.value)
for ch, i in "甲🙂" { print(i, ch) }
print("one\\ntwo\\\\nthree\\t\\r")
'''
FIXTURE = '''let count = 0
fn hidden() => 2
export fn bump() { count++; return 0 }
export fn get() => count
export class Counter(value: i32 = 0) {
    next(): i32 { value++; return value }
}
'''


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


# The seed interprets the whole compiler once per generation chain. A debug
# seed on a shared CI runner can take several times longer than a native one.
SEED_TIMEOUT = 300


def run(cwd, args, status=0, *, address_mib=None, timeout=120):
    def bound_address_space():
        limit = address_mib << 20
        resource.setrlimit(resource.RLIMIT_AS, (limit, limit))

    # Only rustc, invoked separately before bootstrapping, inherits PATH.
    result = subprocess.run(args, cwd=cwd, env={}, stdin=subprocess.DEVNULL,
                            preexec_fn=bound_address_space if address_mib else None,
                            capture_output=True, timeout=timeout)
    require(result.returncode == status and (status or not result.stderr),
            f"{args}: status {result.returncode}, stderr {result.stderr[:500]!r}")
    return result.stdout, result.stderr


def compare(paths):
    baseline = paths[0].read_bytes()
    for path in paths[1:]:
        require(path.read_bytes() == baseline, f"{path} differs from {paths[0]}")
    return baseline


def native_build(out, host, stages, path, name):
    objects, executables = [], []
    for i, compiler in enumerate(stages):
        obj = out / f"{name}-{i}.jxe"
        exe = out / f"{name}-native-{i}"
        run(out, [compiler, path, obj, "--native"])
        run(out, [host, "link", obj, exe])
        objects.append(obj)
        executables.append(exe)
    raw = compare(objects)
    binary = compare(executables)
    require(raw == b"JXE1\n" + binary.hex().encode() + b"\n", f"host altered {name}")
    check_elf(binary)
    return executables


def check_elf(binary):
    require(176 < len(binary) <= MAX_IMAGE_BYTES and binary.startswith(b"\x7fELF\x02\x01\x01")
            and binary[16:24] == b"\x02\0\x3e\0\x01\0\0\0"
            and binary[52:58] == b"\x40\0\x38\0\x02\0"
            and binary[64:72] == b"\x01\0\0\0\x05\0\0\0"
            and int.from_bytes(binary[24:32], "little") == 0x4000B0
            and int.from_bytes(binary[96:104], "little") == len(binary)
            and binary[120:128] == b"\x51\xe5\x74\x64\x06\0\0\0", "invalid ELF")


def native_storage(seed, out, native):
    # Force a move past live data, then grow at the cursor. The final
    # array and template results must fit a 16 MiB process address limit.
    source = out / "storage.jx"
    source.write_text('''const xs: i32[] = []
const alias = xs
for i in 0..4 { xs.push(i) }
const keep = [7, 9]
for i in 4..1048576 { alias.push(i) }
const text = "甲🙂01234567890123456789012345678901234567890123456789"
const saved = `${text}${keep}${text}`
let last = ""
for i in 0..160000 { last = `${i}甲${keep}🙂` }
print(xs.length, xs[3], xs[4], xs[65536], alias.pop(), xs.length, keep, saved, last)
''')
    exe = standalone(out, native, source)
    require(run(out, [exe], address_mib=16) == run(out, [seed, "run", source.name]),
            "array and template storage")
    # Check both lexer paths across escapes and interpolation. Offsets
    # count Unicode scalars, including the prefix before the first quote.
    source = out / "literal-runs.jx"
    lines = ['const prefix = "甲🙂"']
    for size in (127, 128, 129, 8192):
        chunk = "乙" * (size - 1) + "🙂"
        lines.append(f'print("{chunk}\\n{chunk}", `{chunk}${{prefix}}{chunk}\\t{chunk}`)')
    source.write_text("\n".join(lines))
    exe = standalone(out, native, source)
    require(run(out, [exe]) == run(out, [seed, "run", source.name]), "literal runs")
    print("Native array growth and template scratch reuse match the seed")


def native_growth(out, native):
    # A read, building the parsed tree, encoding it and copying the write
    # arguments each cross the 1 MiB growth increment. Keep earlier aliases live.
    source = out / "growth.jx"
    source.write_text('''import { readText, writeTextNew } from "std.fs"
class State(value: i64)
const first = State(42)
const alias = first
const before = [first]
const input, readError = readText("big-input.json", 4194304)
if readError == null {
    const obj = JSON.parse(input)
    const text = JSON.stringify(obj)
    const count, writeError = writeTextNew("big-output.json", text)
    for i in 0..300000 { alias.value += 1 }
    if writeError == null { print(readError, count, writeError, before[0].value, first.value, input == text) }
    else { print(writeError) }
} else { print(readError) }
''')
    exe = standalone(out, native, source)
    payload = {"values": [1, 2.5, 9007199254740993], "body": "甲🙂" * 320000}
    data = json.dumps(payload, separators=(",", ":"), ensure_ascii=False).encode()
    (out / "big-input.json").write_bytes(data)
    expected = f"null {len(data)} null 300042 300042 true\n".encode()
    require(run(out, [exe], address_mib=64) == (expected, b"")
            and (out / "big-output.json").read_bytes() == data, "arena growth across services")

    # A short file with a large limit must fit in a small address space.
    # Cross the first growth boundary mid-scalar and probe the exact limit.
    source = out / "read-growth.jx"
    source.write_text('''import {readText} from "std.fs"
fn read(limit:i32) {
    const text,err=readText("chunk.txt",limit)
    if err==null { print(text.length,text[text.length-1]) }
    else { print(err) }
}
read(16777216)
read(65538)
read(65537)
''')
    exe = standalone(out, native, source)
    (out / "chunk.txt").write_text("x" * 65535 + "甲")
    require(run(out, [exe], address_mib=8) ==
            ("65536 甲\n65536 甲\nTooLarge\n".encode(), b""), "bounded file scratch growth")

    # Keep enough headroom to rebuild even with embedded service code.
    bounded = out / "bounded.jxe"
    require(run(out, [native[-1], DRIVER, bounded, "--native"], address_mib=144) == (b"", b""),
            "native compiler must rebuild within 144 MiB")
    compare([bounded, out / "native3.jxe"])

    # An actual compile must fail before publication under memory pressure.
    dest = out / "no-space.jxe"
    result = run(out, [native[-1], DRIVER, dest, "--native"], 1, address_mib=8)
    require(result == (b"", b"native arena exhausted\n") and not dest.exists(),
            f"partial compiler output under memory pressure: {result!r}")
    print("Native arena growth, live aliases and failed expansion verified")

    # A 90k-node chain takes the traversal queue across an arena boundary.
    # Repeated stores under the same limit require all marks and scratch
    # space to be restored, even when the destination already holds the root.
    source = out / "deep-graph.jx"
    source.write_text('''class Chain(next,index:i32)
let root=null
for i in 0..90000 { root=Chain(root,i) }
const holder={}
for i in 0..12 { holder.root=root }
let cursor=holder.root
let count=0
while cursor!=null { count++; cursor=cursor.next }
print(count,holder.root.index,holder.root.next.index)
''')
    exe = standalone(out, native, source)
    require(run(out, [exe], address_mib=8) == (b"90000 89999 89998\n", b""), "graph scratch")
    print("Native cycle traversal restores 90000 nodes and reuses scratch")


def join_boundaries(out, host, native, bytecode):
    # Seven values keep chunk boundaries out of phase with the pattern.
    pieces = ["a", "中文", "", "😀", "end", "9", "_"]
    sizes = [0, 1, 2, 3, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 95, 96, 97,
             1023, 1024, 1025, 32767, 32768, 32769, 32831, 32832, 32833, 36863, 36864, 36865, 65536]
    source = out / "join-boundaries.jx"
    source.write_text(f'''import {{ join }} from "./compiler/lexer"
fn probe(n:i32) {{
    const pieces = {json.dumps(pieces, ensure_ascii=False)}
    const parts: string[] = []
    for i in 0..n {{ parts.push(pieces[i % pieces.length]) }}
    print(join(parts))
}}
for n in {sizes} {{ probe(n) }}
''')
    expected = "".join("".join(pieces[i % len(pieces)] for i in range(n)) + "\n" for n in sizes).encode()
    obj = source.with_suffix(".jxb")
    run(out, [native, source, obj])
    require(run(out, [host, "run", obj]) == (expected, b""), "JXB join boundaries")
    for exe in native_build(out, host, [native, bytecode], source, source.stem):
        require(run(out, [exe]) == (expected, b""), "native join boundaries")
    print(f"Verified {len(sizes)} UTF-8 join sizes across batch boundaries")


def native_capacity(out, host, native, bytecode):
    source = out / "capacity.jx"
    # This workload exhausted the fixed 256 MiB compiler arena.
    additions = 48000
    source.write_text("let x=0\n" + "x+=1\n" * additions + 'print(x,"ok")\n')
    run(out, [native, source, "capacity.jxb"])
    instructions = (out / "capacity.jxb").read_bytes().count(b"\n") - 1
    require(instructions > 65536, "capacity fixture too small")
    expected = (f"{additions} ok\n".encode(), b"")
    require(run(out, [host, "run", "capacity.jxb"]) == expected, "large bytecode execution")
    executables = native_build(out, host, [native, bytecode], source, "capacity")
    for exe in executables:
        require(exe.stat().st_size > 2 << 20 and run(out, [exe]) == expected,
                "native program beyond the old 2 MiB limit")

    # Exercise the writer independently of the AST budget. Pad a tiny exit
    # program with repeated blocks, leaving space for one UTF-8 constant.
    source = out / "transport.jx"
    source.write_text('''import { newImage } from "./compiler/elf"
import { writeTextNew } from "std.fs"
import { arg } from "std.process"
const value, missing = arg(0)
const mode = missing == null ? value : ""
const image = newImage()
image.header()
image.bytes("b83c00000031ff0f05")
let block = "90"
for i in 0..19 { block += block }
const end = LIMIT - (mode == "code" ? 0 : 11)
while image.offset() + 524288 <= end { image.bytes(block) }
image.bytes(block.slice(0, (end - image.offset()) * 2))
if mode == "code" { image.byte(0) }
else { image.stringLabel(mode == "pool" ? "甲x" : "甲") }
const output = image.finish()
if image.problem != "" { print(image.problem) }
else {
    const n, err = writeTextNew("limit.jxe", output)
    if err == null { print(n, err) } else { print(err) }
}
'''.replace("LIMIT", str(MAX_IMAGE_BYTES)))
    run(out, [native, source, "transport.jxe", "--native"])
    run(out, [host, "link", "transport.jxe", "transport"])
    obj = out / "limit.jxe"
    for mode in ["code", "pool"]:
        require(run(out, ["./transport", mode]) == (b"JXE1 output exceeds 16 MiB\n", b"")
                and not obj.exists(), f"oversized {mode} published")
    require(run(out, ["./transport", "exact"]) == (f"{MAX_TRANSPORT} null\n".encode(), b""),
            "exact JXE1 output")
    run(out, [host, "link", obj, "limit-elf"])
    image = bytearray((out / "limit-elf").read_bytes())
    check_elf(image)
    require(len(image) == MAX_IMAGE_BYTES and image[176:185] == bytes.fromhex("b83c00000031ff0f05")
            and image.count(0x90, 185, -11) == MAX_IMAGE_BYTES - 196
            and image[-11:] == b"\x01\0\0\0\x03\0\0\0" + "甲".encode(), "ELF padding or UTF-8")
    require(run(out, ["./limit-elf"]) == (b"", b""), "exact ELF execution")
    image.append(0)
    image[96:112] = len(image).to_bytes(8, "little") * 2
    (out / "oversized.jxe").write_bytes(b"JXE1\n" + image.hex().encode() + b"\n")
    _, err = run(out, [host, "link", "oversized.jxe", "oversized"], 1)
    require(b"oversized program" in err and not (out / "oversized").exists(), "oversized link")
    print(f"Native image boundary verified: {instructions} instructions, {MAX_TRANSPORT} JXE1 bytes")


def decode_native(obj, exe, reference=None):
    raw = obj.read_bytes()
    binary = bytes.fromhex(raw[5:-1].decode("ascii"))
    require(raw == b"JXE1\n" + binary.hex().encode() + b"\n", "malformed native transport")
    check_elf(binary)
    if reference:
        compare([reference, obj])
    with exe.open("xb") as output:
        output.write(binary)
    exe.chmod(0o700)


def native_generations(seed, out):
    # This runs before rustc or jxb is invoked. The compiler emits every
    # byte of the image. Decode only the canonical transport of trusted
    # builds and compare each subsequent image before executing it.
    compilers, objects = [], []
    driver = [seed, "run", DRIVER, "--"]
    for i in range(1, 4):
        obj = out / f"native{i}.jxe"
        exe = out / f"native{i}"
        require(run(out, [*driver, DRIVER, obj, "--native"], timeout=SEED_TIMEOUT if i == 1 else 120)
                == (b"", b""), "native rebuild")
        decode_native(obj, exe, objects[0] if objects else None)
        compilers.append(exe)
        objects.append(obj)
        driver = [exe]
    binary = compare(compilers)
    require(b"JXB1\nfn " not in binary, "unexpected embedded bytecode")
    print(f"Native 1/2/3 identical: {len(binary)} bytes ELF, SHA-256 {hashlib.sha256(binary).hexdigest()}")
    return compilers


def standalone(out, native, source):
    """Verify all three native outputs before running a standalone example."""
    objects = []
    for i, compiler in enumerate(native, 1):
        obj = out / f"{source.stem}-stage{i}.jxe"
        run(out, [compiler, source.name, obj, "--native"])
        objects.append(obj)
    compare(objects)
    exe = out / source.stem
    decode_native(objects[0], exe)
    return exe


def check_tui(out, compile_program):
    # Isolated Python (-I) excludes the tools directory from sys.path.
    probe = runpy.run_path(str(ROOT / "tools/tui_probe.py"))
    commands = {}

    def launch(name, source=None, *, env=None, error=False, exit_code=0):
        if name not in commands:
            path = out / f"{name}.jx"
            if source is None:
                shutil.copyfile(ROOT / "examples/tui.jx", path)
            else:
                path.write_text(source)
            commands[name] = compile_program(path)
            path.unlink()
            if source is None:
                frame, _ = run(out, commands[name])
                require(len(frame.splitlines()) == 23 and b"\x1b" not in frame
                        and b"RPM 3300 / line" in frame and b"3D / housing" in frame,
                        f"redirected dashboard: {commands[name]}")
        return probe["terminal"](commands[name], out, env, error, exit_code)

    # Compare compiler outputs before opening a PTY, then replay inputs only
    # once per backend. The two TERM settings share the same dashboard binary.
    probe["events"](launch)
    probe["dashboard"](launch)
    probe["reopen"](launch)


def native_json(seed, out, native):
    # No Rust or bytecode host in this path. Compile before choosing the
    # arguments, remove the source, then decode with an independent reader.
    source = out / "report.jx"
    shutil.copyfile(ROOT / "examples/json_encode.jx", source)
    exe = standalone(out, native, source)
    cases = [[], ["京都", 'a"b', "🙂", "", "a\\b", "x\ny", "\x7f\x85\u2028\u2029"]]
    expected = [run(out, [seed, "run", source.name, "--", *args]) for args in cases]
    source.unlink()
    for args, output in zip(cases, expected):
        actual = run(out, [exe, *args])
        require(actual == output and json.loads(actual[0]) ==
                dict(count=len(args), names=args, note=None), "standalone JSON encoding")
    print("Native JSON.stringify matches the seed and Python after source removal")


def native_json_input(seed, out, native):
    source = out / "read-json.jx"
    shutil.copyfile(ROOT / "examples/json_read.jx", source)
    exe = standalone(out, native, source)
    path = out / "input.json"
    cases = [
        r' {"京都":[true,false,null,{},[],{"\u0000":"\ud83d\ude42"}]} ',
        "[-9223372036854775808,9007199254740993,9223372036854775807,-0,1.0,5e-324]",
        "[" * 64 + "null" + "]" * 64,
        '"运行时"',
    ]
    expected = []
    for data in cases:
        path.write_text(data)
        expected.append(run(out, [seed, "run", source.name, "--", path.name]))
    source.unlink()
    for data, output in zip(cases, expected):
        path.write_text(data)
        actual = run(out, [exe, path.name])
        require(actual == output and json.loads(actual[0]) == json.loads(data),
                "standalone JSON decoding")
    for data, reason in [(r'"\uD800"', b"missing low surrogate"),
                         ("1e-999", b"number outside f64 range"),
                         ("9223372036854775808", b"integer outside i64 range"),
                         ('{"京":0,"京":1}', b"at byte 14: duplicate object key")]:
        path.write_text(data)
        stdout, stderr = run(out, [exe, path.name], 1)
        require(not stdout and reason in stderr, f"JSON input diagnostic: {stderr!r}")
    print("Native JSON.parse matches the seed and Python after source removal")


def native_formatter(seed, out, native):
    # The standalone path must work before even building the Rust JXB1 host.
    fmt = out / "fmt"
    for i, compiler in enumerate(native):
        obj = out / ("fmt.jxe" if i == 0 else f"fmt-stage{i+1}.jxe")
        run(out, [compiler, "compiler/fmt.jx", obj, "--native"])
        if i:
            compare([out / "fmt.jxe", obj])
        else:
            decode_native(obj, fmt)

    case = out / "format tests"
    case.mkdir()
    path = case / "输入.jx"
    name = str(path.relative_to(out))
    original = "fn 加(x:i32,y:i32){\r\nreturn x+y;\r\n}\r\nprint(加(1,2));\r\n".encode()
    path.write_bytes(original)
    path.chmod(0o750)
    before = path.stat()
    vm = [seed, "run", "compiler/fmt.jx", "--", name]
    preview = run(out, vm)
    require(run(out, [fmt, name]) == preview and preview[0] != original, "native preview")
    require(run(out, [fmt, name, "--check"], 1) == run(out, [*vm, "--check"], 1),
            "first changed position")
    dest = case / "copy.jx"
    run(out, [fmt, name, "--out", dest])
    require(b"AlreadyExists" in run(out, [fmt, name, "--out", dest], 1)[1], "exclusive copy")
    require(dest.read_bytes() == preview[0] and path.read_bytes() == original, "preview or copy changed input")
    require(run(out, [fmt, name, "--write"])[0] == f"{name}: written\n".encode(), "native save")
    saved = path.stat()
    require(path.read_bytes() == preview[0] and saved.st_ino != before.st_ino
            and (saved.st_mode, saved.st_uid, saved.st_gid) == (before.st_mode, before.st_uid, before.st_gid),
            "replacement metadata")
    require(run(out, [fmt, name, "--check"]) == (b"", b""), "check after save")
    require(run(out, [fmt, name, "--write"])[0] == f"{name}: no changes\n".encode()
            and path.stat().st_ino == saved.st_ino, "repeated save replaced the file")

    # Formatting inserts two spaces. The exact limit must remain readable,
    # and output that would cross it must never be published.
    prefix = b"let n=1 //"
    exact = prefix.ljust((1 << 20) - 2, b"x")
    path.write_bytes(exact)
    run(out, [fmt, name, "--write"])
    require(path.stat().st_size == 1 << 20, "exact output limit")
    run(out, [fmt, name, "--check"])
    path.write_bytes(exact + b"xx")
    require(b"formatted output too large" in run(out, [fmt, name, "--write"], 1)[1]
            and path.read_bytes() == exact + b"xx", "oversize format published")

    # Exercise absolute paths, legacy syntax and inputs that must never be executed.
    path.write_text("import {missing} from './absent'\nfunction ok(x){return x===1;};;\nprint(1/0)")
    flags = ["--fix", "--migrate"]
    migrated = run(out, [*vm, *flags])[0]
    run(out, [fmt, path, *flags, "--write"])
    require(path.read_bytes() == migrated, "native migration")
    for data in [b"let x =", b"\xff", b" " * 1048577]:
        path.write_bytes(data)
        require(run(out, [fmt, name, "--write"], 1) == run(out, [*vm, "--write"], 1)
                and path.read_bytes() == data, "invalid input changed")

    path.write_bytes(original)
    def short_write():
        # A short first write followed by EFBIG, in this child only.
        signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
        resource.setrlimit(resource.RLIMIT_FSIZE, (4, 4))

    failed = subprocess.run([fmt, name, "--write"], cwd=out, env={}, capture_output=True,
                            preexec_fn=short_write, timeout=20)
    require(failed.returncode == 1 and b"IoError" in failed.stderr
            and path.read_bytes() == original and set(case.iterdir()) == {path, dest},
            "failed temporary write changed input or left a temporary")

    link = case / "link.jx"
    link.symlink_to(path.name)
    require(b"regular file" in run(out, [fmt, link, "--write"], 1)[1] and link.is_symlink(),
            "symlink replaced")
    link.unlink()
    link.hardlink_to(path)
    require(b"regular file" in run(out, [fmt, path, "--write"], 1)[1], "hardlink replaced")
    link.unlink()
    for mode, message in [(0o444, b"read-only"), (0o1750, b"regular file")]:
        path.chmod(mode)
        require(message in run(out, [fmt, name, "--write"], 1)[1], "unsafe mode accepted")
    path.chmod(0o600)
    try:
        os.setxattr(path, "user.jx", b"preserve")
    except OSError as error:
        if error.errno not in (errno.ENOTSUP, errno.EPERM):
            raise
    else:
        require(b"extended attributes" in run(out, [fmt, name, "--write"], 1)[1]
                and os.getxattr(path, "user.jx") == b"preserve", "extended metadata lost")
    require(path.read_bytes() == original and set(case.iterdir()) == {path, dest},
            "rejected save changed input or left a temporary")

    replacement_probe(seed, case, native[-1])
    print(f"Native formatter and guarded replacement verified: {fmt.stat().st_size} bytes ELF")


def replacement_probe(seed, case, compiler):
    # Direct ABI probe: a mismatch beyond the first read chunk, a different
    # length, empty input/output and a multi-byte byte count.
    (case / "replace.jx").write_text('''import {replaceTextIfUnchanged as save} from "std.fs"
fn attempt(path, old, value) {
    const n, err = save(path, old, value)
    if err != null { print(err) } else { print(n) }
}
let prefix = "x"
for i in 0..13 { prefix += prefix }
attempt("data", prefix+"b", "wrong")
attempt("data", "", "wrong")
attempt("data", prefix+"a", "")
attempt("data", "", "甲🙂")
attempt("", "", "")
''')
    run(case, [compiler, "replace.jx", "replace.jxe", "--native"])
    decode_native(case / "replace.jxe", case / "replace")
    target = case / "data"
    payload = b"x" * 8192 + b"a"
    target.write_bytes(payload)
    expected = run(case, [seed, "run", "replace.jx"])
    require(expected[0].count(b"source changed") == 2 and expected[0].endswith(b"0\n7\nInvalidPath\n"),
            "unexpected VM replacement result")
    target.write_bytes(payload)
    require(run(case, [case / "replace"]) == expected and target.read_bytes() == "甲🙂".encode()
            and not list(case.glob(".jx-*")), "replacement ABI or stale cleanup")


def check_clocks(out, command):
    # Linux CLOCK_MONOTONIC has the same origin in parent and child. Check
    # the actual units, not just the order, without pinning a random value.
    before_ms = time.time_ns() // 1_000_000
    before_ns = time.monotonic_ns()
    stdout, _ = run(out, command)
    after_ns = time.monotonic_ns()
    after_ms = time.time_ns() // 1_000_000
    fields = stdout.split()
    require(len(fields) == 3 and all(n.isdigit() for n in fields),
            f"invalid clock or random sample from {command}: {stdout!r}")
    wall, start, end = map(int, fields)
    require(before_ms <= wall <= after_ms and before_ns <= start < end <= after_ns,
            f"clocks outside runtime for {command}: {stdout!r}")


def check_platform(out, command):
    # Directory order is unspecified. The program accepts either ordering
    # but checks the NUL separator and the exact UTF-8 byte budget.
    with TemporaryDirectory(dir=out, prefix="平台-") as directory:
        cwd = Path(directory)
        (cwd / "full").mkdir()
        (cwd / "full/甲").write_bytes(b"keep")
        (cwd / "full/x").touch()
        (cwd / "bad").mkdir()
        (cwd / "bad" / os.fsdecode(b"\xff")).touch()
        for env, values in [
            ({}, "NotFound NotFound NotFound NotFound"),
            ({"JX_TEST_LONG": "other", "JX_TEST": "甲=🙂", "JX_EMPTY": "", "JX_BAD": b"\xff"},
             "[甲=🙂] [] InvalidUtf8 NotFound"),
        ]:
            with subprocess.Popen(command, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
                try:
                    stdout, stderr = proc.communicate(timeout=20)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.communicate()
                    raise
            expected = (f"{proc.pid} {proc.pid}\n{cwd.resolve()}\n"
                        "目录/../甲 /a InvalidPath InvalidPath\n4093 InvalidPath\n"
                        "新 0\n新 AlreadyExists NotFound NotEmpty\nNotFound true TooLarge\n"
                        "InvalidUtf8 TooLarge InvalidLimit InvalidPath InvalidLimit\n"
                        f"{values}\nInvalidName InvalidName InvalidName InvalidName\n"
                        "0 1 1\n甲 乙 *\nInvalidPath\nNotFound\nInvalidArgument\n"
                        "runProcess expects a string path and a string[] argument list\n"
                        "0\nTooLarge\n0\nTooLarge\n").encode()
            require(proc.returncode == 0 and not stderr and stdout == expected,
                    f"platform {command}: {proc.returncode} {stdout!r} {stderr!r}")
            require(not (cwd / "新").exists() and (cwd / "full/甲").read_bytes() == b"keep"
                    and (cwd / "full/x").is_file(), "directory edits affected existing entries")


def native_services(seed, out, host, stages):
    (out / "services.jx").write_text(SERVICES)
    (out / "bad-utf8").write_bytes(b"\xed\xa0\x80")
    data = "甲🙂".encode()
    expected = (b"1 ArgOutOfRange ArgOutOfRange\n7\n" + data +
                b"7 2\nInvalidLimit TooLarge InvalidPath InvalidUtf8 AlreadyExists\n")
    tools = [[seed, "run", "services.jx", "--"]]
    tools.extend([exe] for exe in native_build(out, host, stages, "services.jx", "services"))
    for i, tool in enumerate(tools):
        dest = out / f"输出-{i}"
        result = subprocess.run([*tool, dest], cwd=out, env={}, input=data,
                                capture_output=True, timeout=20)
        require(result.returncode == 37 and result.stdout == expected and
                result.stderr == b"stderr\n" and dest.read_bytes() == data, f"file ABI: {result}")
        require(run(out, [*tool, b"\xff"], 1) == (b"InvalidUtf8\n", b""), "invalid argv")
    for compiler in stages:
        result = run(out, [compiler, "bad-utf8", "bad-output.jxb"], 1)
        require(b"InvalidUtf8" in result[1] and not (out / "bad-output.jxb").exists(), "UTF-8")
    print("Native argv, exit status, streams, UTF-8, limits and exclusive publication checked")


def native_frontend(seed, out, host, stages, inputs):
    path = "compiler/main.jx"
    programs = native_build(out, host, stages, path, "parser")
    (out / "invalid-token.jx").write_text("const 甲 = 0x汉")
    (out / "nonprinting.jx").write_text("const 乙 = \x00")
    (out / "overflowing.jx").write_text("print(0x1_0000_0000)")
    for args, status in [(inputs, 0), (["invalid-token.jx", "nonprinting.jx", "overflowing.jx",
                                       "does-not-exist.jx", "bad-utf8"], 1)]:
        expected = run(out, [seed, "run", path, "--", *args], status)
        for exe in programs:
            require(run(out, [exe, *args], status) == expected, "native parser mismatch")
    print(f"Native parser matches the seed on {len(inputs)} source files and 5 diagnostics")


def typed_failures(seed, out, host, stages):
    # Require a clean failure on both paths. Scalar type errors include
    # the expected type on JXB and use a common diagnostic on native.
    point = 'struct P{x:i32}\n'
    cases = [
        ("map-key", COLLECTION_IMPORT + 'Map<string,i32>().set(1,2)', b"expected string"),
        ("queue-value", COLLECTION_IMPORT + 'Queue<i32>().enqueue(false)', b"expected i32"),
        ("vector-bounds", COLLECTION_IMPORT + "const v=Vector<i32>();v.reserve(8);v.insert(1,5)", b"index out of bounds"),
        ("stack-empty", COLLECTION_IMPORT + "Stack<bool>().pop()", b"empty array"),
        ("map-absent", COLLECTION_IMPORT + "Map<bool,i32>().get(false)", b"index out of bounds"),
        ("queue-empty", COLLECTION_IMPORT + "Queue<string>().peek()", b"index out of bounds"),
        ("vector-json", COLLECTION_IMPORT + "JSON.stringify(Vector<i32>())", b"JSON.stringify does not support private fields"),
        ("generic-nominal", "class Box<T>(x:T)\nconst x=Box(false);const y:Box<i32> = x", b"expected m0.Box<i32>"),
        ("generic-store", "class Box<T>(x:T)\nconst a=Box(1);a.x=false", b"expected i32"),
        ("callback-arg", STEP + "const f=fn Step(n)=>n\nf(false)", b"expected i32"),
        ("callback-write", STEP + 'fn make(x:i32):Step=>fn Step(n){x="wrong";return n}\nconst f=make(0);f(1)',
         b"expected i32"),
        ("callback-cycle", STEP + "fn make():Step {let f:Step=fn Step(n)=>n;f=fn Step(n)=>f(n);return f}\nmake()",
         b"property assignment would create a cycle"),
        ("callback-json", STEP + "JSON.stringify([fn Step(n)=>n])", b"JSON.stringify does not support private fields"),
        ("part-cycle", "class H(xs:A[]){add(x:A)=>xs.push(x)} class A(...H([]))\nconst a=A();a.add(a)",
         b"array push would create a cycle"),
        ("part-json", "class H\nclass A(...H)\nclass B(x:i32):A\nJSON.stringify([B(1)])",
         b"JSON.stringify does not support private fields"),
        ("part-nominal", "class H\nclass A(...H)\nconst h:H=A()", b"expected m0.H"),
        ("part-arg", "interface I {f(x:i32):i32} class H {f(x)=>1} class A(...H):I\nA().f(false)", b"expected i32"),
        ("part-tail", "interface I {f(n:i32):i32} class H {f(n:i32)=>n==0 ? false : a.f(n-1)} "
                      "class A(...H):I\nconst a=A();a.f(100000)", b"expected i32"),
        ("pattern-array", "const []='abc'", b"array destructuring requires an array"),
        ("pattern-arg", "fn f([x])=>x\nf('abc')", b"array destructuring requires an array"),
        ("pattern-loop", "for {x} in [1] {}", b"object destructuring requires an object"),
        ("pattern-bounds", "for [a,b] in [[1]] {}", b"index out of bounds"),
        ("pattern-tdz", "let a=1; {let [a]=[a]}", b"cannot access 'a' before initialization"),
        ("pattern-write", "let x:bool=true;[x]=[1]", b"expected bool"),
        ("pattern-early", "fn f([a,b],x:i32=3)=>b\nf([],false)", b"expected i32"),
        ("iface-lookalike", "interface I {f():i32} class B {f()=>1}\nconst i:I=B()", b"expected @m0.I"),
        ("iface-origin", 'import {View as V} from "./contract"\ninterface View {view():View;read():i32}\n'
                         'class B:View {view()=>this;read()=>1}\nconst v:V=B()', b"expected @m1.View"),
        ("iface-array", "interface I {} class B:I\nlet bs:B[]=[B()];let xs:I[]=bs", b"incompatible array element type"),
        ("iface-bridge-arg", "interface I {f(x:i32):i32} class A {f(x)=>1} class B:A,I\nB().f(false)", b"expected i32"),
        ("iface-bridge-result", "interface I {f():i32} class A {f()=>1==1} class B:A,I\nB().f()", b"expected i32"),
        ("cycle-array", "const xs=[null]\nxs[0]=xs", b"array assignment would create a cycle"),
        ("cycle-interface", "interface I {n():i32} class B(xs:I[]=[]):I {n()=>xs.length}\nconst b=B();b.xs.push(b)",
         b"array push would create a cycle"),
        ("cycle-field", "class A(x=null)\nconst a=A();const b=A(a);a.x=b", b"property assignment would create a cycle"),
        ("cycle-object", "const a={};const b=[{r:a}];a.x=b", b"property assignment would create a cycle"),
        ("cycle-parsed", """const o=JSON.parse('{}');o['child']=[o]""", b"property assignment would create a cycle"),
        ("subclass-field", "class A(x:i32)\nclass B:A\nconst b=B(1);b.x=false", b"expected i32"),
        ("sibling", "class A\nclass B:A\nclass C:A\nlet xs:B[]=[C()]", b"expected m0.B"),
        ("override-arg", "class A {f(x:i32)=>x}\nclass B:A {f(x)=>2}\nB().f(false)", b"expected i32"),
        ("override-ret", "class A {f():i32=>1}\nclass B:A {f()=>1==1}\nB().f()", b"expected i32"),
        ("literal-type", "class C(n:i32=1)\nC{n:false}", b"expected i32"),
        ("raw-push", "const xs=[1];xs.push(2)", b"requires a dynamic array"),
        ("fixed-pop", "const xs:[i32;1]=[1];xs.pop()", b"requires a dynamic array"),
        ("size", "const xs:[i32;2]=[1]", b"expected array of length"),
        ("kind", "const xs:[i32;1]=[1];const ys:i32[]=xs", b"incompatible array kind"),
        ("element", "const xs:i32[]=[];const ys:bool[]=xs", b"incompatible array element type"),
        ("nested-size", "const xs:[i32;2][]=[];xs.push([1])", b"expected array of length"),
        ("nested-init", "const xs:i32[][]=[[false]]", b"expected i32"),
        ("alias-set", "const xs=[1];const ys:i32[]=xs;xs[0]=false", b"expected i32"),
        ("alias-push", "const xs:string[]=[];const ys=xs;ys.push(2)", b"expected string"),
        ("nested-set", "const xs:bool[][]=[[true]];const ys=xs[0];ys[0]=1", b"expected bool"),
        ("ctor", point + "const p=P{x:false}", b"expected i32"),
        ("field-type", point + "const p=P{x:1};const q=p;q.x=false", b"expected i32"),
        ("class-type", "class A(x:string)\nconst a=A('');a.x=true", b"expected string"),
        ("nominal", point + "struct Q{x:i32}\nconst a:P[]= [Q{x:1}]", b"expected m0.P"),
        ("parsed-alias", point + '''const o=JSON.parse('{"x":1}');const p:P=o''', b"expected m0.P"),
        ("json-missing", point + "const p:P=JSON.parse('{}')", b"JSON.parse missing field"),
        ("json-extra", point + '''const p:P=JSON.parse('{"x":1,"y":2}')''', b"JSON.parse unexpected field"),
        ("json-child", point + "const ps:P[]=JSON.parse('[{}]')", b"JSON.parse missing field"),
    ]
    for name, source, error in cases:
        path = f"typed-{name}.jx"
        (out / path).write_text(source)
        run(out, [seed, "run", path], 1)
        obj = out / f"typed-{name}.jxb"
        run(out, [stages[0], path, obj])
        stdout, stderr = run(out, [host, "run", obj], 1)
        require(not stdout and error in stderr, f"{name}: bytecode {stderr!r}")
        native = b"type mismatch" if error.startswith(b"expected ") and name not in ("size", "nested-size") else error
        for exe in native_build(out, host, stages, path, f"typed-{name}"):
            stdout, stderr = run(out, [exe], 1)
            require(not stdout and native in stderr, f"{name}: native {stderr!r}")
    print(f"{len(cases)} typed failures confirmed on seed, bytecode and native")


def runtime_messages(seed, out, host, stages):
    imports = """import {buffer,borrowRead as share,borrowWrite as lock,read,write as put,
release,close,tryClose,state} from "std.resource"
import {slot,pending,status} from "std.task"
import {argCount} from "std.process"
"""
    # Caught errors carry the seed VM's text, including a mistyped argument
    # to a standard library function that the compiler writes in JX.
    cases = [
        """fn pick(a,r,c){if c{return [[share(a)]]};return [r]}
const a=buffer(1);const b=buffer(1)
const r=share(b)
const deep=argCount()==0
try {const v=pick(a,r,!deep);print(read(v[0][0],0))} catch(e){print(e)}
try {const v=pick(a,r,deep);print(read(v[0],0))} catch(e){print(e)}
try {const v=pick(a,r,deep);print(release(v[0]))} catch(e){print(e)}
try {const v=pick(a,r,deep);print(put(v[0],0,1))} catch(e){print(e)}
print(release(r),tryClose(a),tryClose(b))
""",
        """import {findAll} from "std.regex"
const hits=findAll("[A-Z]+-[0-9]+","JX-42 RX-7")
for hit in hits {print(hit.text)}
try {for item in hits[0] {print(item)}} catch(e) {print(e)}
""",
        """struct Link { n:i32, next:Link[] }
let a=Link { n: 0, next: [] }
for i in 1..2000 { a=Link { n: i, next: [a] } }
const s=String(a)
print(s.length, s.slice(0, 18), a.n)
""",
    ]
    worker_cases(seed, out, host, stages[-1], "message", imports, [(body, "") for body in cases], production=True)
    # The production backend rejects these shapes before running them.
    dynamic = """fn box(v,c){if c{return [[v]]};return [v]}
const b=buffer(1)
const q=slot()
const deep=argCount()==0
try {print(tryClose(box(b,deep)[0]))} catch(e){print(e)}
try {print(state(box(b,deep)[0]))} catch(e){print(e)}
try {print(share(box(b,deep)[0]))} catch(e){print(e)}
try {print(pending(box(q,deep)[0]))} catch(e){print(e)}
try {print(status(box(q,deep)[0]))} catch(e){print(e)}
"""
    worker_cases(seed, out, host, stages[-1], "message-dynamic", imports, [(dynamic, "")])
    # The seed VM displays any depth. Both self-hosted backends open 65536
    # nested containers, then fail cleanly instead of exhausting the stack.
    for links in (32768, 32769):
        name = f"display-depth-{links}"
        path = name + ".jx"
        (out / path).write_text(f"""struct Link {{ n:i32, next:Link[] }}
let a=Link {{ n: 0, next: [] }}
for i in 1..{links} {{ a=Link {{ n: i, next: [a] }} }}
try {{ print(String(a).length) }} catch(e) {{ print(e) }}
""")
        expected, _ = run(out, [seed, "run", path])
        if links > 32768:
            expected = b"display depth limit\n"
        obj = out / (name + ".jxb")
        run(out, [stages[-1], path, obj])
        exe, = native_build(out, host, [stages[-1]], path, name)
        for cmd in [[host, "run", obj], [exe]]:
            stdout, _ = run(out, cmd)
            require(stdout == expected, f"{cmd}: {stdout[:80]!r}")
    # Bytecode operand errors use the seed's text. Native keeps its common
    # scalar diagnostic, like its type guards.
    name = "operand-messages"
    path = name + ".jx"
    probes = ['1 - any("a")', '1 < any("a")', '1 & any("a")', '~any("a")', '-any("a")', '!any(1)',
              'any("a") + any(1)', 'any("a") - any("b")', 'any(1.5) & 1']
    (out / path).write_text("fn any(x)=>x\nconst xs:[i32;2]=[0,0]\n" +
                            "".join(f"try {{ print({p}) }} catch(e) {{ print(e) }}\n" for p in probes) +
                            'try { const ys:[i32;2]=JSON.parse("[1]");print(ys) } catch(e) { print(e) }\n')
    expected, _ = run(out, [seed, "run", path])
    obj = out / (name + ".jxb")
    run(out, [stages[-1], path, obj])
    stdout, _ = run(out, [host, "run", obj])
    require(stdout == expected, f"operand messages: {stdout!r} != {expected!r}")
    exe, = native_build(out, host, [stages[-1]], path, name)
    stdout, _ = run(out, [exe])
    require(stdout.count(b"native scalar type mismatch") == len(probes), f"native operands: {stdout!r}")
    # Uncaught diagnostics escape control characters, as the seed and the
    # production backend do, so thrown text cannot forge terminal output.
    name = "escaped-diagnostic"
    path = name + ".jx"
    (out / path).write_text('const x = "a\\tb\x1b[31m\x85\x7fc"\n'
                            'try {throw x} catch(e) {print(e == x)}\nthrow x + "\\n!"\n')
    escaped = b"a\\tb\\u{1b}[31m\\u{85}\\u{7f}c\\n!"
    obj = out / (name + ".jxb")
    run(out, [stages[-1], path, obj])
    exe, = native_build(out, host, [stages[-1]], path, name)
    app = out / f"{name}-production"
    run(out, [seed, "build", path, "-o", app])
    for cmd in [[seed, "run", path], [host, "run", obj], [exe], [app]]:
        stdout, stderr = run(out, cmd, 1)
        require(stdout == b"true\n" and escaped in stderr, f"{cmd}: {stdout!r} {stderr!r}")
    # An arithmetic operator method in tail position reuses its frame, as a
    # call does, so deep operator recursion matches the seed and production.
    tails = [
        """class Count { operator +(n: i32): i32 => n == 0 ? 42 : this + (n - 1) }
print(Count() + 50000)
""",
        """class Down { operator -(n: i32): i32 { if n == 0 { return 7 }; return this - (n - 1) } }
print(Down() - 100000)
""",
        """class M(k: i32) { operator *(n: i32): i32 => n == 0 ? k : M(k + 1) * (n - 1) }
class Rank(v: i32) { compareTo(o: i32): i32 => v - o }
fn lt(r: Rank, n: i32): bool => r < n
class Sum { operator +(n: i32): i32 => n == 0 ? 0 : 1 + (this + (n - 1)) }
print(M(0) * 30000, lt(Rank(1), 2), lt(Rank(5), 2), Sum() + 900)
""",
    ]
    worker_cases(seed, out, host, stages[-1], "operator-tail", imports, [(body, "") for body in tails], production=True)
    # Like the seed VM, both backends allow 1024 nested calls. A caught limit
    # restores the depth of the catching frame; tail calls never count.
    depths = [
        """fn r(n:i32):i32 => n == 0 ? 0 : 1 + r(n-1)
fn probe(n:i32):string { try { return String(r(n)) } catch(e) { return e } }
print(probe(1000), probe(2000), probe(1021), probe(1022), probe(1023), probe(5))
""",
        """fn even(n:i32):bool => n == 0 ? true : odd(n-1)
fn odd(n:i32):bool => n == 0 ? false : even(n-1)
fn evenD(n:i32):bool { if n == 0 { return true }; const r = oddD(n-1); return r }
fn oddD(n:i32):bool { if n == 0 { return false }; const r = evenD(n-1); return r }
print(even(100000), evenD(1000))
try { print(evenD(1100)) } catch(e) { print(e) }
print(evenD(900))
""",
        # A cleanup starts a fresh count but is itself the first level.
        """fn r(n:i32):i32 => n == 0 ? 0 : 1 + r(n-1)
fn probe(n:i32):string { try { return String(r(n)) } catch(e) { return e } }
fn g() { print(probe(1020), probe(1021), probe(1022)) }
fn run():i32 { defer g(); return 0 }
run()
defer g()
print("body")
""",
    ]
    worker_cases(seed, out, host, stages[-1], "call-depth", imports, [(body, "") for body in depths], production=True)
    # A function can assign a module binding before its declaration runs.
    early = """fn rhs():i32 { print("rhs"); return 3 }
fn early():i32 { value = rhs(); return value }
print(early())
let value: i32 = 7
"""
    worker_cases(seed, out, host, stages[-1], "early-write", "", [(early, "cannot access 'value' before initialization")],
                 production=True)
    # Updates and borrow-restricted arithmetic keep scalar operators but
    # never call a class operator.
    restricted = """class V(n:i32) {
    operator +(o:i32):i32 { print("called"); return n + o }
    compareTo(o:i32):i32 { print("called"); return n - o }
}
fn rhs():i32 { print("rhs"); return 1 }
let x = V(1)
print(x + 1 == 2, x < 2)
let k = 1
k += rhs()
try { x += rhs() } catch(e) { print(e) }
const vs = [V(2)]
try { vs[0] += 1 } catch(e) { print(e) }
let z = 0
{ const p = &z; try { print(x < 1, raw p[0]) } catch(e) { print(e) } }
{ const p = &z; print(k < 3, raw p[0] + 1) }
fn f(a, b) => b + raw a[0]
{ let q = 3; const r = &q; try { print(f(r, x)) } catch(e) { print(e) }; print(f(r, 4)) }
let s = "a"
s += "b"
print(k, s)
x++
"""
    reason = "operator overloads are not allowed in updates or restricted borrow expressions"
    worker_cases(seed, out, host, stages[-1], "restricted", "", [(restricted, reason)])
    # An inlined projection keeps its i32 parameter conversion. Calling a
    # module value runs the arguments before the lookup fails.
    calls = """fn s(n:i32):i32 { print("arg", n); return n }
fn at(a:i32[], i:i32) => &a[i]
fn part(a:i32[], i:i32, j:i32) => &a[i..j]
let h = 1
const k = 2
fn viaLet():i32 => h(s(1))
fn viaConst():i32 => k(x: s(2))
const a:i32[] = [4, 5, 6]
{ const p = at(a, 1.0); raw p[0] += 10; print(raw p[0]) }
{ const q = part(a, 1.0, 3); print(q.length, raw q[1]) }
try { const r = at(a, 1.5); print(raw r[0]) } catch(e) { print(e) }
try { const r = part(a, 0.5, s(4)); print(r.length) } catch(e) { print(e) }
try { print(viaLet()) } catch(e) { print(e) }
try { print(viaConst()) } catch(e) { print(e) }
print(h(s(3)))
"""
    worker_cases(seed, out, host, stages[-1], "value-calls", "", [(calls, "unknown function 'h'")])
    # A parameter holding a non-callback value is not callable, with or
    # without callbacks elsewhere in the program.
    plain = """fn s() { print("arg"); return 1 }
fn f(h) => h(s())
fn g(h, n) => h(n, x: s())
try { print(f(2)) } catch(e) { print(e) }
try { print(g("x", 1)) } catch(e) { print(e) }
try { print(f([1])) } catch(e) { print(e) }
try { print(f(null)) } catch(e) { print(e) }
print(f(3))
"""
    mixed = STEP + """fn s() { print("arg"); return 1 }
fn run(h, n) => h(n)
const inc = fn Step(n) => n + 1
print(run(inc, 4))
try { print(run(7, s())) } catch(e) { print(e) }
print(run(inc, 9))
print(run("x", s()))
"""
    # A function or type name is no value; reading one fails at run time.
    names = """import {sqrt} from "std.math"
interface I { f(): i32 }
struct P { x: i32 }
class C(x)
fn inc(n) => n + 1
fn f(h) => 1
fn k() => inc
print(0)
try { print(f(inc)) } catch(e) { print(e) }
try { print(k()) } catch(e) { print(e) }
try { print(sqrt) } catch(e) { print(e) }
try { print(I) } catch(e) { print(e) }
try { print(P) } catch(e) { print(e) }
try { const g = String; print(g) } catch(e) { print(e) }
print(C)
"""
    worker_cases(seed, out, host, stages[-1], "type-values", "", [(names, "unknown variable 'C'")])
    # Generic class names behave the same. Writing any of these names runs a
    # plain value first, while an update fails on its read.
    generic = """fn s() { print("rhs"); return 1 }
class Box<T>(x: T)
fn inc() => 1
print(0)
try { print(Box) } catch(e) { print(e) }
try { Box = s() } catch(e) { print(e) }
try { inc = s() } catch(e) { print(e) }
try { Box += s() } catch(e) { print(e) }
const b: Box<i32> = Box(2)
print(b.x)
print(Box)
"""
    # Like the seed VM, a missing property names itself on any receiver.
    properties = """class C(x) { m() => 1 }
struct P { x: i32 }
fn read(o) => o.y
print(0)
try { print(C(1).m) } catch(e) { print(e) }
try { print(P { x: 1 }.y) } catch(e) { print(e) }
for v in [5, "s", [1], null] { try { print(read(v)) } catch(e) { print(e) } }
try { C(1).newKey = 1 } catch(e) { print(e) }
print(read(C(1)))
"""
    worker_cases(seed, out, host, stages[-1], "name-values", "",
                 [(generic, "unknown variable 'Box'"), (properties, "property 'y' not found")])
    # Like the seed VM, range endpoints are i32 values only and a JSON
    # binding names the struct it decodes.
    typed = """struct Row { n: i32, enabled: bool }
for x in 0..3 { print(x) }
try { for x in 0..2.0 { print(x) } } catch(e) { print(e) }
try { const r: Row = JSON.parse('{"n":2}'); print(r.n) } catch(e) { print(e) }
try { const r: Row = JSON.parse('{"n":2,"enabled":true,"extra":1}'); print(r.n) } catch(e) { print(e) }
let f = 1.5
f++
print(f)
for x in 0..true {}
"""
    worker_cases(seed, out, host, stages[-1], "typed-values", "", [(typed, "range endpoints must be i32")])
    worker_cases(seed, out, host, stages[-1], "param-calls", "",
                 [(plain, "value is not callable"), (mixed, "value is not callable")])
    print("Runtime messages and display depth match the seed")


def literal_spread(seed, out, host, stages):
    path = "spread.jx"
    (out / path).write_text('''const xs=[1,2]
fn change() {xs[0]=9;return 0}
const result=[...xs,change(),...xs]
const input=JSON.parse('{"a":3,"a-b":null,"items":[1,2]}')
const obj={a:1,...input,a:4}
obj.items[0]=10
print(JSON.stringify(result),JSON.stringify(obj),input.a,input.items[0])
const fixed:[i32;3]=[0,...xs]
print(fixed)
try {print([...null,change()])} catch(e) {print(e)}
try {print({...xs})} catch(e) {print(e)}
''')
    expected = b'''[1,2,0,9,2] {"a":4,"a-b":null,"items":[10,2]} 3 10
[0, 9, 2]
array spread requires an array
object spread requires a dynamic object
'''
    obj = out / "spread.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "spread-production"])
    commands = [[seed, "run", path], [out / "spread-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "spread"))
    for cmd in commands:
        require(run(out, cmd) == (expected, b""), f"literal spread: {cmd}")


def variadic_calls(seed, out, host, stages):
    path = "variadic.jx"
    (out / "collect.jx").write_text('''export fn show(first=7,...xs) {print(first,JSON.stringify(xs))}
export fn typed(first:i32,...xs:i32[]) {print(first,JSON.stringify(xs))}
''')
    (out / path).write_text('''import {show as log,typed} from "./collect.jx"
class Point(x:i32,y:i32=1) { total():i32 => x+y }
fn pair(a,b=3) {print(a,b)}
fn change(xs) {xs[0]=9;return 0}
const row=JSON.parse('[1,2]')
print(Point(...row).total(),Point(...[4]).total())
log(...[])
log(first:4)
log(null,...row,change(row),...row)
typed(...row,3)
try {typed(1,...JSON.parse('[false]'))} catch(e) {print("bad type")}
try {pair(...[])} catch(e) {print(e)}
try {pair(...row,3)} catch(e) {print(e)}
pair(...[4])
try {log(...null,change(row))} catch(e) {print(e)}
fn later() {
    const xs=[1,2,3]
    defer log(...xs)
    defer log(4,5,6)
    xs[0]=9
}
later()
fn mismatch() {defer pair(...[]);print("before arity")}
fn invalid() {defer typed(1,...JSON.parse('[false]'));print("before type")}
try {mismatch()} catch(e) {print(e)}
try {invalid()} catch(e) {print("bad type")}
''')
    expected = b'''3 5
7 []
4 []
null [1,2,0,9,2]
9 [2,3]
bad type
wrong argument count for 'pair'
wrong argument count for 'pair'
4 3
array spread requires an array
4 [5,6]
1 [2,3]
before arity
wrong argument count for 'pair'
before type
bad type
'''
    obj = out / "variadic.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "variadic-production"])
    commands = [[seed, "run", path], [out / "variadic-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "variadic"))
    for cmd in commands:
        require(run(out, cmd) == (expected, b""), f"variadic calls: {cmd}")


def nullish_calls(seed, out, host, stages):
    path = "nullish.jx"
    (out / path).write_text('''class C(n:i32) {add(x:i32):i32=>n+x}
fn key() {print("key");return 1}
fn read(x) => x?.add(key()) ?? -1
const missing=null
print(missing?.absent.value,missing?.[key()],read(missing))
print(read(C(4)))
print([null,0]?.[key()] ?? 9)
print(false ?? true ? 1 : 2,0 ?? key(),null ?? null ?? "fallback")
try {print((missing?.field).length)} catch(e) {print("group")}
try {print([1]?.[key()] ?? 1)} catch(e) {print("bounds")}
''')
    expected = b'''null null -1
key
5
key
0
2 0 fallback
group
key
bounds
'''
    obj = out / "nullish.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "nullish-production"])
    commands = [[seed, "run", path], [out / "nullish-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "nullish"))
    for cmd in commands:
        require(run(out, cmd) == (expected, b""), f"nullish expressions: {cmd}")


def logical_calls(seed, out, host, stages):
    path = "logic.jx"
    (out / path).write_text('''fn mark(v) {print("mark",v);return v}
fn read(row) {
    let x=row?.flag
    x ??= mark(false)
    return x && mark(true) || false
}
const row=JSON.parse('{"flag":true,"items":[null,0]}')
print(false && mark(true),true || mark(false))
print(read(row),read(null))
row.items[mark(0)] ??= mark(7)
row.items[mark(1)] ??= mark(8)
row.missing ??= mark(9)
{row.flag ??= later;row.items[0] ??= later;let later=1}
print(row.missing,JSON.stringify(row.items))
print(false ?? true || true,true || false && false)
try {print(true && row.items[0])} catch(e) {print("bad bool")}
try {row.items[3] ??= mark(1)} catch(e) {print("bounds")}
''')
    expected = b'''false true
mark true
mark false
true false
mark 0
mark 7
mark 1
mark 9
9 [7,0]
false true
bad bool
bounds
'''
    obj = out / "logic.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "logic-production"])
    commands = [[seed, "run", path], [out / "logic-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "logic"))
    for cmd in commands:
        require(run(out, cmd) == (expected, b""), f"logical operators: {cmd}")


def nullable_calls(seed, out, host, stages):
    path = "nullable.jx"
    (out / path).write_text('''fn next(x:?i32):?i32 {
    if x==null {return null}
    x+=1
    return x+1
}
fn ready(s:?string):bool => s!=null && s.length>0
fn check(flag:?bool, n:?i64, x:?f64) {
    flag ??= false
    flag ||= ready("ok")
    flag &&= !ready(null)
    n ??= 0
    if x==null {return}
    print(flag,n+1,x*2.0)
}
fn mark():bool {print("mark");return true}
const row={flag:false,items:[true]}
row.flag &&= mark()
row.items[0] ||= mark()
row.flag ||= mark()
print(row.flag,row.items[0],next(null),next(40))
check(null,4294967296,1.25)
check(false,null,0.0)
''')
    expected = b"mark\ntrue true null 42\ntrue 4294967297 2.5\ntrue 1 0\n"
    obj = out / "nullable.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "nullable-production"])
    commands = [[seed, "run", path], [out / "nullable-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "nullable"))
    for cmd in commands:
        require(run(out, cmd) == (expected, b""), f"nullable scalars: {cmd}")
    for bad in ("print(x+1)", "if x!=null {x=null;print(x+1)}",
                "if x!=null {let x:?i32=null;print(x+1)}", "print((x ?? null)+1)"):
        (out / path).write_text("fn f(x:?i32) {" + bad + "}")
        for cmd in ([seed, "check", path], [stages[-1], path, "invalid-null.jxb"]):
            _, err = run(out, cmd, 1)
            require(b"null check" in err, f"unguarded nullable: {bad} {err!r}")


def nullable_imports(seed, out, host, stages):
    # Only the dependency spells ?T. Its client republishes an inferred alias.
    (out / "nullable-source.jx").write_text('''export fn lookup(ok:bool):?i32 => ok ? 41 : null
export let current:?i32=41
export const fallback:i32=42
export fn clear():i32 {current=null;return 1}
''')
    (out / "nullable-middle.jx").write_text('''import {lookup as get} from "./nullable-source"
export const cached=get(true)
export fn add(value:i32,delta:i32):i32 => value+delta
''')
    path = "nullable-client.jx"
    imports = '''import {lookup as read,current,clear,fallback} from "./nullable-source"
import {cached as start,add} from "./nullable-middle"
'''
    (out / path).write_text(imports + '''fn show(ok) {
    const x=read(ok)
    if x==null {return}
    print(add(delta:1,value:x))
}
fn change(ok:bool) {
    let x=0
    if ok {x=read(true)}
    if x!=null {print(x+1)}
}
fn fill():i32 {let x=read(false);x??=fallback;return x+1}
show(false)
show(true)
if start!=null {print(start+2)}
change(true)
print(fill())
if current!=null {
    const snapshot=current
    clear()
    print(snapshot+1)
}
print(current ?? 7)
''')
    obj = out / "nullable-client.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "nullable-client-production"])
    commands = [[seed, "run", path], [out / "nullable-client-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "nullable-client"))
    for cmd in commands:
        require(run(out, cmd) == (b"42\n43\n42\n43\n42\n7\n", b""), f"nullable imports: {cmd}")
    for bad in ("print(read(true)+1)", "let alias=read(false);print(alias+1)",
                "print(start+1)", "print(add(delta:1,value:read(false)))",
                "if current!=null {clear();print(current+1)}",
                "if current!=null {print(clear()+current)}",
                "if current!=null {let n=true ? clear() : 1;print(current+1)}",
                "fn f(){let x=read(true);if x!=null {x=null;print(x+1)}}",
                "if current!=null && read(false)!=null {print(current+1)}"):
        (out / path).write_text(imports + bad)
        for cmd in ([seed, "check", path], [stages[-1], path, "bad-nullable-client.jxb"]):
            _, err = run(out, cmd, 1)
            require(b"null check" in err, f"nullable import: {bad} {err!r}")


def inferred_returns(seed, out, host, stages):
    (out / "result-source.jx").write_text('''export fn lookup(found:bool):?i32 => found ? 41 : null
''')
    (out / "result-relay.jx").write_text('''import {lookup as fetch} from "./result-source"
export fn forward(ok:bool) => pick(ok)
export fn filled(ok:bool) => forward(ok) ?? 7
export fn guarded(ok:bool) {
    const x=forward(ok)
    if x==null {return 0}
    return x
}
fn pick(ok:bool) {
    if ok {return 41}
    const candidate=fetch(ok)
    return candidate
}
export const cached=forward(true)
export fn fromCache()=>resolved
const resolved=late()
fn late()=>fetch(false) ?? fallback()
fn fallback()=>6
''')
    (out / "result-plain.jx").write_text('''export fn direct(ok:bool) => ok ? 41 : null
export fn partial(ok:bool) {if ok {return 5}}
export fn stored(ok:bool) {let x=null;if ok {x=5};return x}
export fn first(n:i32) {if n==0 {return 1};return second(n-1)}
fn second(n:i32) {if n==0 {return null};return first(n-1)}
''')
    path = "result-client.jx"
    imports = '''import {forward as read,filled,guarded,cached,fromCache} from "./result-relay"
import {direct,partial,first,stored} from "./result-plain"
'''
    (out / path).write_text(imports + '''fn use(ok:bool) {
    const item=read(ok)
    if item==null {return}
    print(item+1)
}
use(false)
use(true)
print(filled(false)+1,guarded(false)+1,guarded(true)+1)
print(cached ?? 0,direct(false) ?? 9,partial(false) ?? 2,fromCache()+1,stored(false) ?? 0)
''')
    obj = out / "result-client.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "result-client-production"])
    commands = [[seed, "run", path], [out / "result-client-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "result-client"))
    for cmd in commands:
        require(run(out, cmd) == (b"42\n8 1 42\n41 9 2 7 0\n", b""), f"inferred results: {cmd}")
    for bad in ("print(read(true)+1)", "fn bad():i32=>read(false)", "print(cached+1)",
                "print(direct(false)+1)", "print(partial(false)+1)", "print(first(1)+1)",
                "print(stored(false)+1)"):
        (out / path).write_text(imports + bad)
        for cmd in ([seed, "check", path], [stages[-1], path, "bad-result.jxb"]):
            _, err = run(out, cmd, 1)
            require(b"null check" in err, f"unguarded inferred result: {bad} {err!r}")
    # No annotations or other nullable functions to activate inference.
    (out / path).write_text("fn stop(){return}\nprint(stop()+1)")
    for cmd in ([seed, "check", path], [stages[-1], path, "bad-bare-result.jxb"]):
        _, err = run(out, cmd, 1)
        require(b"null check" in err, f"bare return: {err!r}")


def nullable_reads(seed, out, host, stages):
    (out / "nullable-source.jx").write_text("""interface Read {call(n:i32):?i32}
const read=fn Read(n)=>n>0?n:null
export fn through(n:i32)=>read(n)
export fn samples(n:i32)=>[through(n),1]
export fn first(n:i32)=>samples(n)[0]
export fn resolved()=>cached[0]
const cached=[through(0) ?? fallback()]
fn fallback()=>6
""")
    path = "nullable-reads.jx"
    client = '''import {through,samples,first,resolved} from "./nullable-source"
interface Read {call(n:i32):?i32}
fn make():Read => fn Read(n)=>n>0?n:null
fn apply(f:Read,n:i32)=>f(n)
fn local(n:?i32)=>[n,1]
const read=make()
const alias=read
const absent=fn Read(n)=>null
const zero=fn Read(n)=>0
const values=[through(0),1]
const copy=values
'''
    (out / path).write_text(client + """const result=apply(alias,41)
if result!=null {print(result+1)}
print(read(0) ?? 7,alias.call(1) ?? 8,absent(2) ?? 9,zero(2) ?? 4)
print(copy.length,copy[0] ?? 5,local(0)[0] ?? 6,samples(0)[0] ?? 7,first(3) ?? 8,resolved()+1)
""")
    obj = out / "nullable-reads.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "nullable-reads-production"])
    commands = [[seed, "run", path], [out / "nullable-reads-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "nullable-reads"))
    for cmd in commands:
        require(run(out, cmd) == (b"42\n7 1 9 0\n2 5 0 7 3 7\n", b""), f"nullable reads: {cmd}")
    for bad in ("through(0)", "alias.call(0)", "read(0)", "make().call(1)", "apply(alias,1)",
                "absent(1)", "zero(1)", "copy[0]", "values[1]", "local(null)[0]",
                "[read(0),1][0]", "samples(3)[0]", "first(0)"):
        (out / path).write_text(client + f"print({bad}+1)")
        for cmd in ([seed, "check", path], [stages[-1], path, "bad-reads.jxb"]):
            _, err = run(out, cmd, 1)
            require(b"null check" in err, f"unguarded read: {bad} {err!r}")

    # Returning either an array or its own indexed result must converge.
    (out / path).write_text(client + """
fn mixed(b:bool){if b{return [through(0)]};return mixed(true)[0]}
print(mixed(false) ?? 0)
""")
    for cmd in ([seed, "check", path], [stages[-1], path, "mixed-reads.jxb"]):
        _, err = run(out, cmd, 1)
        require(b"null check" in err, f"recursive mixed return: {err!r}")


def nullable_writes(seed, out, host, stages):
    (out / "stored.jx").write_text("""export fn lookup(ok:bool):?i32=>ok?41:null
export fn rows(ok:bool)=>[[lookup(ok)]]
export const published=[2,"x"]
const backing=published
backing[0]=lookup(false)
export fn latest()=>published[0]
export fn write(xs,n:?i32) {
    const alias=xs
    alias.push(n)
    return xs
}
export fn store(n:?i32) {
    const grid=[[1,"x"]]
    const row=grid[0]
    row[0]=n
    return grid
}
""")
    path = "array-writes.jx"
    source = """import {lookup,rows,write,store,published,latest} from "./stored"
const seed=1
const xs=[seed,"x"]
const independent=[seed,"y"]
const alias=xs
alias[0]=lookup(true)
let current=[2,"x"]
const old=current
current=[3,"x"]
current[0]=lookup(false)
const grid=store(null)
const row=grid[0]
const bytes:i32[]=[1]
const saved=write(bytes,0)
fn safe(flag:bool) {
    const a=[5,"x"]
    if flag {a[0]=lookup(false);return 2}
    return a[0]
}
fn branch(flag:bool) {
    const a=[5,"x"]
    let dest=a
    if flag {dest=[3,"x"]}
    dest[0]=lookup(false)
    return a[0]
}
"""
    (out / path).write_text(source + """const v=xs[0]
if v!=null {print(v+1)}
print(old[0]+1,current.length,current[0] ?? 7,saved.pop() ?? 8)
print(grid.length,row.length,row[0] ?? 9,rows(true)[0][0] ?? 0)
print(published[0] ?? 5,latest() ?? 6,safe(false)+1,branch(false) ?? 7,independent[0]+1)
""")
    obj = out / "array-writes.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "array-writes-production"])
    commands = [[seed, "run", path], [out / "array-writes-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "array-writes"))
    for cmd in commands:
        require(run(out, cmd) == (b"42\n3 2 7 0\n1 2 9 41\n5 6 6 7 2\n", b""), f"array writes: {cmd}")
    for bad in ("print(xs[0]+1)", "print(alias[1]+1)", "print(current[0]+1)",
                "print(saved[0]+1)", "print(saved.pop()+1)", "print(grid[0][0]+1)",
                "print(row[0]+1)", "print(rows(false)[0][0]+1)", "xs[0]+=1",
                "print(published[0]+1)", "print(latest()+1)", "print(branch(false)+1)",
                "bytes.push(lookup(true))", "bytes[0]=lookup(false)"):
        (out / path).write_text(source + bad)
        for cmd in ([seed, "check", path], [stages[-1], path, "bad-write.jxb"]):
            _, err = run(out, cmd, 1)
            require(b"null check" in err, f"nullable write: {bad} {err!r}")


def nullable_call_writes(seed, out, host, stages):
    path = "call-writes.jx"
    (out / "call-store.jx").write_text("""export fn store(dst,n:?i32):i32 {
    const alias=dst
    alias[0]=n
    return 4
}
export fn append(xs,n:?i32) {xs.push(n)}
""")
    (out / "call-relay.jx").write_text("""import {store as write} from "./call-store"
export fn relay(grid,n:?i32) {later(grid[0],n)}
fn later(row,n:?i32) {write(n:n,dst:row)}
""")
    (out / "call-copy.jx").write_text("""export fn copy(a,x) {a[0]=x}
export fn update(x,grid) {copy(x:x,a:grid[0])}
export fn guarded(a,x) {if x==null {return};a[0]=x}
export fn fill(a,x) {a[0]=x ?? 7}
export fn save(a,x) {a.push(x)}
export fn defaults(dst,x=readDefault(),y=x) {dst[0]=y}
fn readDefault():?i32=>null
export fn assign(dst,x) {dst[0]=x;return 0}
export fn saveDefault(dst,x=null,flag=assign(dst,x)) {}
export fn writeRow(grid,row=grid[0],x=null) {row[0]=x}
export fn fromGrid(dst,grid,row=grid[0],x=row[0]) {dst[0]=x}
export fn load(dst,a,k=assign(a,null),x=a[0]) {dst[0]=x}
""")
    source = """import {relay} from "./call-relay"
import {copy,update,guarded,fill,save} from "./call-copy"
import {defaults as record,saveDefault,writeRow} from "./call-copy"
import {fromGrid,load,assign} from "./call-copy"
import {append,store} from "./call-store"
fn local(n:?i32) {const xs=[1,"y"];store(xs,n);return xs[0]}
fn detach(dst,n:?i32) {dst=[3,"new"];dst[0]=n}
fn safe(dst,n:?i32) {dst[0]=n ?? fallback()}
fn fallback()=>7
const grid=[[1,"x"]]
const row=grid[0]
const before=row[0]
relay(grid,null)
const bytes:i32[]=[1]
const alias=bytes
append(alias,0)
const other=[1,"y"]
detach(other,41)
safe(other,null)
fn src():?i32=>null
fn snapshot() {const a=[3,"x"];defer store(a,null);return a[0]}
fn shared() {const a=[3,"x"];defer store(a,null);return a}
fn schedule(a) {defer store(a,null)}
const old=[1,"x"]
let dest=old
{
    defer store(dest,null)
    print(old[0]+1)
    dest=[2,"y"]
}
const scheduled=[1,"x"]
schedule(scheduled)
const table=[[1,"x"]]
const first=table[0]
update(grid:table,x:src())
let known=null
known=[2,"y"]
copy(known,41)
guarded(known,src())
const filled=[3,"x"]
fill(filled,src())
const history:i32[]=[1]
save(history,optional())
fn optional():?i32=>0
fn put(a,x,k) {a[0]=x}
const left=[1,"x"]
const right=[2,"y"]
put(left,right[0],store(right,null))
fn relayDefault(row) {record(row)}
const missing=[0,"a"]
const overrideValue=[0,"b"]
const supplied=[0,"c"]
const skipped=[1,"d"]
const later=[2,"e"]
const matrix=[[3,"f"]]
const otherMatrix=[[4,"g"]]
const spare=[5,"h"]
relayDefault(missing)
record(overrideValue,y:41)
record(supplied,0)
saveDefault(skipped,flag:0)
{
    defer saveDefault(later)
    print(later[0]+1)
}
writeRow(matrix)
writeRow(otherMatrix,spare)
const raw=[[src(),"x"]]
const loaded=[0,"x"]
const saved=[0,"y"]
const changed=[0,"z"]
const prior=[1,"p"]
fromGrid(loaded,raw)
fromGrid(saved,raw,x:41)
load(changed,prior,assign(prior,null))
const copied=[0,"a"]
load(copied,[1,"b"])
"""
    (out / path).write_text(source + """print(before+1,grid[0].length,row[0] ?? 8,grid[0][0] ?? 9)
print(bytes.pop() ?? 5,other[0]+1,local(41) ?? 0)
print(snapshot()+1,dest[0]+1,old[0] ?? 7,shared()[0] ?? 8,scheduled[0] ?? 9)
print(first[0] ?? 6,known[0]+1,filled[0]+1,history.pop() ?? 5,left[0]+1)
print(missing[0] ?? 7,overrideValue[0]+1,supplied[0]+1,skipped[0]+1)
print(later[0] ?? 8,matrix[0][0] ?? 9,otherMatrix[0][0]+1,spare[0] ?? 10)
print(loaded[0] ?? 1,saved[0]+1,changed[0] ?? 2,copied[0] ?? 3)
""")
    obj = out / "call-writes.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "call-writes-production"])
    commands = [[seed, "run", path], [out / "call-writes-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "call-writes"))
    for cmd in commands:
        require(run(out, cmd) == (b"2\n3\n2 2 8 9\n0 8 41\n4 3 7 8 9\n6 42 8 0 3\n"
                                  b"7 42 1 2\n8 9 5 10\n1 42 2 3\n", b""), f"call writes: {cmd}")
    for bad in ("print(row[0]+1)", "print(grid[0][0]+1)", "print(local(1)+1)",
                "print(old[0]+1)", "print(shared()[0]+1)", "print(scheduled[0]+1)",
                "print(first[0]+1)", "print(table[0][0]+1)", "print(history.pop()+1)",
                "copy(known,null);print(known[0]+1)", "print(right[0]+1)",
                "put(k:store(known,null),x:known[0],a:left);print(left[0]+1)",
                "print(missing[0]+1)", "print(later[0]+1)", "print(matrix[0][0]+1)",
                "print(spare[0]+1)", "record(supplied,null);print(supplied[0]+1)",
                "print(loaded[0]+1)", "print(changed[0]+1)", "print(copied[0]+1)",
                "print(bytes.pop()+1)", "alias[0]=src()", "bytes.push(src())"):
        (out / path).write_text(source + bad)
        for cmd in ([seed, "check", path], [stages[-1], path, "bad-call-write.jxb"]):
            _, err = run(out, cmd, 1)
            require(b"null check" in err, f"nullable call write: {bad} {err!r}")


def nullable_spreads(seed, out, host, stages):
    (out / "spread-store.jx").write_text("""export fn put(dst,x=null) {dst[0]=x}
export fn relay(a,x) {put(...[a],...[],x)}
export fn take(x:i32):i32=>x
""")
    path = "spread-writes.jx"
    source = """import {put as write,relay,take} from "./spread-store"
fn read():?i32=>null
fn store(a,x,k=0) {a[0]=x;return 0}
fn save(a,x=1,...tail) {a[0]=x}
fn shrink(xs:i32[]) {xs.pop()}
const safe=[1,"a"]
const rows=[safe]
write(...rows,41)
const fixed:[i32;1]=[40]
const ok=[0,"b"]
write(ok,...fixed)
const a=[41,"c"]
const b=[0,"d"]
store(...[b,a[0],store(a,read())])
const old=[3,"e"]
let dst=old
{
    defer store(...[dst],...[a[0]])
    print(old[0]+1)
    dst=[4,"f"]
}
const grid=[[0,"g"]]
const row=grid[0]
relay(...[...[row],read()])
const missing=[0,"h"]
write(...[missing],...[])
const readings=[read()]
const copied=[...readings]
const variable=[0,"i"]
save(variable,...copied,41)
const empty=JSON.parse("[]")
const tail=[0,"j"]
write(...empty,tail,...empty,41)
const other=[0,"k"]
const xs:i32[]=[1]
const alias=xs
shrink(alias)
write(other,...xs)
"""
    (out / path).write_text(source + """print(safe[0]+1,ok[0]+1,b[0]+1,a[0] ?? 5,old[0] ?? 6,dst[0]+1)
print(row[0] ?? 7,missing[0] ?? 8,variable[0] ?? 9,tail[0]+1,other[0] ?? 10)
print(take(...[read() ?? 11]))
""")
    obj = out / "spread-writes.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "spread-writes-production"])
    commands = [[seed, "run", path], [out / "spread-writes-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "spread-writes"))
    for cmd in commands:
        require(run(out, cmd) == (b"4\n42 41 42 5 6 5\n7 8 9 42 10\n11\n", b""), f"spread writes: {cmd}")
    for expr in ("a[0]", "old[0]", "grid[0][0]", "row[0]", "missing[0]", "variable[0]",
                 "other[0]", "take(...readings)", "take(...[read()])", "take(...empty,read())"):
        (out / path).write_text(source + f"print({expr}+1)")
        for cmd in ([seed, "check", path], [stages[-1], path, "bad-spread-write.jxb"]):
            _, err = run(out, cmd, 1)
            require(b"null check" in err, f"nullable spread: {expr} {err!r}")


def nullable_rest_writes(seed, out, host, stages):
    (out / "rest-store.jx").write_text("""export fn put(x,...rows) {const alias=rows;const row=alias[1];row[0]=x}
export fn safe(x,...rows) {rows[0][0]=x ?? 41}
export fn replace(x,...rows) {rows[0]=x}
""")
    path = "rest-writes.jx"
    source = """import {put as write,safe,replace} from "./rest-store"
fn read():?i32=>null
fn store(row,x) {row[0]=x}
fn put(x,...rows) {store(rows[0],x)}
fn choose(i:i32,x,...rows) {rows[i][0]=x}
fn detached(...rows) {rows[0]=[0,"new"];rows[0][0]=read()}
fn update(...rows) {const old=rows[0];rows[0]=[1,"new"];old[0]=read()}
fn move(...rows) {rows[0]=rows[1];rows[0][0]=read()}
fn keep(...rows) {rows[0]=rows[0];rows[0][0]=read()}
fn other(dst,...rows) {rows[0]=dst;rows[1][0]=read()}
fn relay(x,...rows) {write(x,...rows)}
fn redirect(x,dst,...rows) {rows[1]=dst;write(x,...rows)}
fn forward(...rows) {store(...rows,null)}
fn recursive(k:i32,x,...rows) {
    rows[k][0]=x
    if k>0 {recursive(k-1,x,rows[0],...rows)}
}
const a=[1,"a"]
const b=[2,"b"]
const c=[3,"c"]
const d=[4,"d"]
const e=[5,"e"]
const f=[6,"f"]
const g=[7,"g"]
const h=[8,"h"]
const grid=[[9,"i"]]
const inner=grid[0]
const old=[10,"j"]
const left=[12,"l"]
const right=[13,"r"]
const redirected=[14,"s"]
const direct=[15,"t"]
const shifted=[16,"u"]
let dst=old
{
    defer put(...[null,dst,c])
    print(old[0]+1)
    dst=[11,"k"]
}
put(read(),...grid)
write(read(),a,b,c)
safe(null,a)
replace(read(),c)
write(40,a,c,b)
detached(a)
update(d)
move(a,e)
keep(f)
other(a,b,g)
choose(1,null,h,g)
relay(null,left,right)
redirect(null,redirected,left,c)
forward(direct)
recursive(1,null,shifted,shifted)
"""
    (out / path).write_text(source + """print(a[0]+1,b[0] ?? 1,c[0]+1,d[0] ?? 2,e[0] ?? 3,f[0] ?? 4)
print(g[0] ?? 5,h[0] ?? 6,inner[0] ?? 7,old[0] ?? 8,dst[0]+1)
print(left[0]+1,right[0] ?? 9,redirected[0] ?? 10,direct[0] ?? 11,shifted[0] ?? 12)
""")
    obj = out / "rest-writes.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "rest-writes-production"])
    commands = [[seed, "run", path], [out / "rest-writes-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "rest-writes"))
    for cmd in commands:
        require(run(out, cmd) == (b"11\n42 1 41 2 3 4\n5 8 7 8 12\n13 9 10 11 12\n", b""), f"rest writes: {cmd}")
    for expr in ("b[0]", "d[0]", "e[0]", "f[0]", "g[0]", "h[0]", "inner[0]", "grid[0][0]", "old[0]",
                 "right[0]", "redirected[0]", "direct[0]", "shifted[0]"):
        (out / path).write_text(source + f"print({expr}+1)")
        for cmd in ([seed, "check", path], [stages[-1], path, "bad-rest-write.jxb"]):
            _, err = run(out, cmd, 1)
            require(b"null check" in err, f"nullable rest: {expr} {err!r}")


def nullable_rest_sources(seed, out, host, stages):
    (out / "rest-scalars.jx").write_text("""export fn copy(dst,...xs) {const alias=xs;dst[0]=alias[1]}
export fn safe(dst,...xs) {dst[0]=xs[0] ?? 41}
export fn guarded(dst,...xs) {const x=xs[0];if x==null {return};dst[0]=x}
""")
    path = "rest-sources.jx"
    source = """import {copy as write,safe,guarded} from "./rest-scalars"
fn read():?i32=>null
fn choose(dst,k:i32,...xs) {dst[0]=xs[k]}
fn pair(...xs) {xs[0][0]=xs[1]}
fn relay(...xs) {pair(...xs)}
fn store(dst,x) {dst[0]=x}
fn forward(...xs) {store(...xs)}
fn saved(...xs) {const old=xs[1];xs[1]=41;xs[0][0]=old}
fn reset(...xs) {xs[1]=41;xs[0][0]=xs[1]}
fn shift(dst,...xs) {xs[0]=xs[1];dst[0]=xs[2]}
fn swap(...xs) {xs[1]=xs[2];pair(...xs)}
const a=[1,"a"]
const b=[2,"b"]
const c=[3,"c"]
const d=[4,"d"]
const e=[5,"e"]
const f=[6,"f"]
const g=[7,"g"]
const h=[8,"h"]
const i=[9,"i"]
const j=[10,"j"]
const k=[11,"k"]
const m=[12,"m"]
const n=[13,"n"]
const p=[14,"p"]
const q=[15,"q"]
const r=[16,"r"]
write(a,41,null)
write(b,null,41)
write(c,...[0,read()])
safe(d,null)
guarded(e,null)
relay(f,41,null)
relay(g,null,41)
forward(h,null)
saved(i,null)
reset(j,null)
shift(k,1,null,41)
swap(m,1,null)
choose(n,0,41,null)
const gap=JSON.parse("[]")
write(p,...gap,41,null)
const values=[read()]
write(q,41,...values)
let x=read()
{
    defer write(r,1,x)
    x=41
    print(r[0]+1)
}
"""
    (out / path).write_text(source + """print(a[0] ?? 1,b[0]+1,c[0] ?? 2,d[0]+1,e[0]+1)
print(f[0]+1,g[0] ?? 3,h[0] ?? 4,i[0] ?? 5,j[0]+1,k[0]+1,m[0] ?? 6)
print(n[0] ?? 7,p[0] ?? 8,q[0] ?? 9,r[0] ?? 10)
""")
    obj = out / "rest-sources.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "rest-sources-production"])
    commands = [[seed, "run", path], [out / "rest-sources-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "rest-sources"))
    for cmd in commands:
        expected = b"17\n1 42 2 42 6\n42 3 4 5 42 42 6\n41 8 9 10\n"
        require(run(out, cmd) == (expected, b""), f"rest scalar sources: {cmd}")
    for name in "acghimnpqr":
        (out / path).write_text(source + f"print({name}[0]+1)")
        for cmd in ([seed, "check", path], [stages[-1], path, "bad-rest-source.jxb"]):
            _, err = run(out, cmd, 1)
            require(b"null check" in err, f"nullable rest source: {name} {err!r}")


def resource_handles(seed, out, host, stages):
    imports = """import {buffer,borrowRead as share,borrowWrite as lock,read,write as put,
release,close,tryClose,state,transfer,tryTransfer} from "std.resource"
import {slot,submit,pending,receive,cancel,status,shutdown} from "std.task"
"""
    path = "handle-check.jx"
    (out / path).write_text(imports + """const q=slot()
const b=buffer(1)
const w=lock(b)
const alias=w
print(b,w,q,submit(q,b),state(b),tryTransfer(b)==b)
print(String(b),String(w),String(q),String(submit(q,b)))
print(put(w,0,42),release(alias),release(w),read(share(b),0))
const r=share(b)
print(tryClose(b),close(b),status(submit(q,b)),read(r,0))
print(release(r),state(b),status(submit(q,b)))
const original=buffer(1)
put(lock(original),0,7)
const next=transfer(original)
const t=submit(q,next)
print(state(original),state(next),status(t),status(submit(q,b)))
const received=receive(q)
print(read(share(received),0),status(t),close(received))
const last=submit(q,buffer(0))
print(cancel(t),pending(q),shutdown(q),shutdown(q),status(last),cancel(last))
print(status(submit(q,b)),status(submit(slot(),buffer(0))))
fn inspect(x){print(state(x));return 0}
fn hold(x){
    defer inspect(x)
    const reader=share(x)
    close(x)
    defer inspect(x)
    return read(reader,0)
}
fn ticket(){
    const local=slot()
    return submit(local,buffer(0))
}
fn keep(x){const r=share(x);return r}
fn keepSlot(){const local=slot();return [local]}
print(hold(buffer(1)),status(ticket()))
const x=buffer(1)
for i in 0..3 {
    const w=lock(x)
    put(w,0,i)
    if i==0 {continue}
    break
}
const saved=keep(x)
print(read(saved,0),tryClose(x),release(saved),tryClose(x))
const kept=keepSlot()
print(status(submit(kept[0],buffer(0))),shutdown(kept[0]))
""")
    expected = run(out, [seed, "run", path])
    require(b"<buffer> <lease> <task slot> <ticket>" in expected[0], "opaque handles")
    require(expected[0].endswith(b"closing\nclosed\n0 discarded\n1 false true true\nqueued true\n"),
            "local handle cleanup or escaped handle lifetime")
    obj = out / "handle-check.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "handle-production"])
    commands = [[out / "handle-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "handle-check"))
    for cmd in commands:
        require(run(out, cmd) == expected, f"resource or task handle: {cmd}")
    for i, (body, reason) in enumerate([
        ("buffer(-1)", "buffer size must be in"),
        ("buffer(1048577)", "buffer size must be in"),
        ("read(share(b),1)", "buffer index out of bounds"),
        ("put(share(b),0,42)", "buffer lease is read-only"),
        ("const l=share(b);lock(b)", "buffer borrow conflict"),
        ("const l=lock(b);share(b)", "buffer borrow conflict"),
        ("const l=share(b);close(b);share(b)", "buffer is closing"),
        ("close(b);share(b)", "buffer is closed"),
        ("const l=lock(b);release(l);read(l,0)", "buffer lease already released"),
        ("const l=lock(b);transfer(b)", "cannot transfer a borrowed buffer"),
        ("const other=transfer(b);share(b)", "buffer ownership transferred"),
        ("receive(q)", "task slot is empty"),
        ("shutdown(q);receive(q)", "task slot is disconnected"),
    ]):
        (out / path).write_text(imports + "const b=buffer(1)\nconst q=slot()\n" + body)
        obj = out / f"handle-error-{i}.jxb"
        run(out, [stages[-1], path, obj])
        exe, = native_build(out, host, [stages[-1]], path, f"handle-error-{i}")
        for cmd in ([seed, "run", path], [host, "run", obj], [exe]):
            _, err = run(out, cmd, 1)
            require(reason.encode() in err, f"{body}: {err!r}")
    print("Resource leases, transfers and synchronous task slots verified")


def handle_lifetimes(seed, out, host, stages):
    imports = """import {buffer,borrowRead as share,borrowWrite as lock,read,write as put,
release,close,tryClose,state} from "std.resource"
import {slot,submit,pending,receive,cancel,status,shutdown} from "std.task"
"""
    # Observe the exact last-use point without depending on internal slots.
    cases = [
        ("""const b=buffer(1)
{const a=lock(b);const c=a;const d=[c];if true {const e=d[0];put(e,0,42)}}
print(read(share(b),0),tryClose(b))
""", ""),
        ("""const b=buffer(1)
for i in 0..4 {
    let w=lock(b)
    if i==0 {continue}
    if i>2 {break}
    put(w,0,i)
}
print(read(share(b),0),tryClose(b))
""", ""),
        ("""fn build(b) {
    const q=slot()
    const a=[[q]]
    const t=submit(a[0][0],b)
    if true {print(pending(q),status(t))}
    return t
}
print(status(build(buffer(1))))
""", ""),
        ("""fn escape(b) {const a=share(b);const other=a;return [[other]]}
fn stash(){const q=slot();const a=[q];return a}
const b=buffer(1)
const saved=escape(b)
const q=stash()
print(tryClose(b),release(saved[0][0]),tryClose(b))
print(status(submit(q[0],buffer(0))),pending(q[0]),shutdown(q[0]))
""", ""),
        ("""const a=buffer(1);print(share(a)==share(a),tryClose(a))
const b=buffer(1);print(String(share(b)),tryClose(b))
const c=buffer(1);print([share(c)].length,tryClose(c))
const d=buffer(1);print(share(d),tryClose(d));print(tryClose(d))
const e=buffer(1);print(`${share(e)} ${tryClose(e)}`)
""", ""),
        ("""fn end(b):bool=>tryClose(b)
fn tail(b):bool {const r=share(b);return end(b)}
fn ordinary(b):bool {const r=share(b);defer release(r);return end(b)}
fn step(b,n:i32):bool {const l=lock(b);return n==0 ? end(b) : step(b,n-1)}
print(tail(buffer(1)),ordinary(buffer(1)),step(buffer(1),20000))
""", ""),
        ("""fn inspect(t):string=>status(t)
fn tail(b):string {const a=[slot()];return inspect(submit(a[0],b))}
fn ordinary(b):string {const q=slot();defer shutdown(q);return inspect(submit(q,b))}
print(tail(buffer(1)),ordinary(buffer(1)))
""", ""),
        ("""const b=buffer(1)
fn step(n:i32){return walk(n)}
fn walk(n:i32):bool {
    const l=lock(b)
    return n>0 ? (n>1 ? step(n-1) : step(0)) : true
}
print(walk(20000),tryClose(b))
""", ""),
        ("""fn observe(b,x,y){print(x,y);return tryClose(b)}
fn probe(b){const w=lock(b);return observe(b,put(w,0,7),read(w,0))}
print(probe(buffer(1)))
""", ""),
        ("""const b=buffer(1)
fn fail():i32 {throw "interrupted"}
try {print(share(b),fail())} catch(e) {print(e,tryClose(b))}
""", ""),
        ("""fn probe(b):bool=>tryClose(b)
fn scan(b):bool {
    for item in [share(b),share(b)] {return probe(b)}
    return false
}
fn check(t):string=>status(t)
fn inspect(b):string {
    for q in [slot()] {return check(submit(q,b))}
    return "bad"
}
print(scan(buffer(1)),inspect(buffer(1)))
""", ""),
        ("""fn fail():i32 {throw "index"}
const b=buffer(1)
const c=buffer(1)
try {read(share(b),fail())} catch(e) {print(e,tryClose(b))}
try {put(lock(c),0,fail())} catch(e) {print(e,tryClose(c))}
""", ""),
        ("""const b=buffer(1)
const c=buffer(1)
{defer print(share(b));defer read(share(c),0);print(tryClose(b),tryClose(c))}
print(tryClose(b),tryClose(c))
""", ""),
        ("""const b=buffer(1)
const c=buffer(1)
for item in [share(b),share(b)] {print(read(item,0));break}
for item in [share(c),share(c)] {continue}
print(tryClose(b),tryClose(c))
""", ""),
        ("""const b=buffer(1)
fn fail():i32 {throw "array"}
try {const items=[share(b),share(buffer(fail()))]} catch(e) {print(e,tryClose(b))}
""", ""),
        ("""const b=buffer(1)
fn keep(b){for item in [share(b)] {return item};return share(b)}
const saved=keep(b)
print(tryClose(b),read(saved,0),release(saved),tryClose(b))
""", ""),
        ("""const b=buffer(1)
{const r=share(b);print(String(r),tryClose(b))}
print(tryClose(b))
const c=buffer(1)
share(c)
print(tryClose(c))
""", ""),
        ("""const b=buffer(1)
switch (1) { case 1: const r=share(b); print(read(r,0)); break; default: print("wrong") }
print(tryClose(b))
""", ""),
    ]
    for tail, error in [("return 1", ""), ("return 1%0", "remainder by zero")]:
        cases.append(("""fn poll(b):i32 {print(state(b));return 0}
fn work(b):i32 {defer poll(b);const a=[share(b),share(b)];close(b);defer poll(b);""" +
                      tail + "}\nwork(buffer(1))\n", error))
    worker_cases(seed, out, host, stages[-1], "lifetime", imports, cases, production=True)
    print("Lexical handle aliases, temporary consumption and tail cleanup verified")


def handle_rebinding(seed, out, host, stages):
    imports = """import {buffer,borrowRead as share,borrowWrite as lock,read,write,release,tryClose,close,state} from "std.resource"
import {slot as channel,submit,status,pending,receive,shutdown,cancel} from "std.task"
"""
    cases = [
        """const a=buffer(1)
let r=share(a)
fn reset(){r=share(buffer(1));return tryClose(a)}
print(reset(),tryClose(a))
let q=channel()
const t=submit(q,buffer(1))
fn replace(){q=channel();return status(t)}
print(replace(),status(t))
""",
        """let q=channel()
const t=submit(q,buffer(1))
{const aliases=[[q]];q=channel();print(status(t),pending(aliases[0][0]))}
print(status(t),cancel(t))
{const unused=submit(q,buffer(0))}
print(pending(q),state(receive(q)),pending(q))
""",
        """let q=channel()
const t=submit(q,buffer(1))
if true {defer cancel(t);const keep=q;q=channel()}
print(status(t))
const other=submit(q,buffer(1))
if true {const keep=q;defer cancel(other);q=channel()}
print(status(other))
""",
        """const a=buffer(1)
const b=buffer(1)
let r=share(a)
{const x=r;const y=[r,r];r=share(b);print(close(a),state(a),read(x,0),read(y[1],0))}
print(state(a),tryClose(b))
r=share(buffer(1))
print(tryClose(b))
""",
        """const a=buffer(1)
const b=buffer(1)
{let w=lock(a);write(w,0,9);w=lock(b);print(tryClose(a),tryClose(b));write(w,0,3)}
print(read(share(b),0),tryClose(b))
""",
        """fn send(b){
    let q=channel()
    const t=submit(q,b)
    {const keep=q;q=channel();print(status(t),pending(keep))}
    return t
}
print(status(send(buffer(1))))
""",
        """const a=buffer(1)
const b=buffer(1)
let r=share(a)
{defer read(r,0);r=share(b);print(tryClose(a),tryClose(b))}
print(tryClose(a),tryClose(b))
""",
        """let q=channel()
const t=submit(q,buffer(1))
{defer shutdown(q);q=channel();print(status(t),pending(q))}
print(status(t),pending(q))
""",
        """const b=buffer(1)
let r=share(b)
r=r
print(r==r,read(r,0),tryClose(b))
r=share(buffer(1))
print(tryClose(b))
""",
        """const a=buffer(1)
let r=share(a)
fn stop(){throw "stop"}
try {const copy=[r];r=share(buffer(1));print(tryClose(a));stop()} catch(e) {print(e,tryClose(a))}
""",
        """const b=buffer(1)
let r=share(b)
fn fail():i32 {throw "abort"}
try {r=share(buffer(fail()))} catch(e) {print(e,read(r,0),tryClose(b))}
r=share(buffer(1))
print(tryClose(b))
""",
        """const a=buffer(1)
let r=share(a)
fn move():i32 {r=share(buffer(1));print(tryClose(a));return 0}
print(read(r,move()),tryClose(a))
""",
        """let q=channel()
fn replace(){q=channel();return buffer(1)}
print(status(submit(q,replace())),pending(q))
""",
        """fn run(b){
    let r=share(b)
    for i in 0..40 {
        const copy=r
        r=share(b)
        if i%2==0 {continue}
        print(read(copy,0))
    }
}
const b=buffer(1)
run(b)
print(tryClose(b))
""",
        """fn keep(b){
    let r=share(b)
    const alias=[r]
    r=share(buffer(1))
    return alias
}
const b=buffer(1)
const saved=keep(b)
print(tryClose(b),read(saved[0],0),release(saved[0]),tryClose(b))
""",
        """fn make(b) {
    let q=channel()
    q=channel()
    const t=submit(q,b)
    return q
}
const q=make(buffer(1))
print(pending(q),shutdown(q))
""",
        """const a=buffer(1)
{let w=lock(a);w=w;write(w,0,8)}
print(read(share(a),0),tryClose(a))
""",
        """const a=buffer(1)
const b=buffer(1)
const c=buffer(1)
let r=share(a)
fn inner(){r=share(b);print(tryClose(a),tryClose(b));return c}
r=share(inner())
print(tryClose(b),tryClose(c))
""",
        """const a=buffer(1)
let r=share(a)
const b=buffer(1)
{let r=lock(b);write(r,0,6);r=lock(buffer(1));print(tryClose(b),tryClose(a))}
r=share(buffer(1))
print(tryClose(a))
""",
        """let q=channel()
const t=submit(q,buffer(1))
{const first=q;q=channel();const t2=submit(q,buffer(1));q=channel()
print(status(t),status(t2),pending(first),pending(q))}
print(status(t))
""",
        """const b=buffer(1)
let r=share(b)
{const keep=r;print(release(r),release(keep));r=share(buffer(1));print(tryClose(b))}
print(release(r))
""",
        """const a=buffer(1)
const b=buffer(1)
let w=lock(a)
{errdefer release(w);w=lock(b);print(tryClose(a),tryClose(b))}
print(tryClose(a))
""",
        """const a=buffer(1)
fn probe(b):bool=>tryClose(b)
fn run(b):bool {
    let r=share(buffer(1))
    r=share(b)
    return probe(b)
}
print(run(a))
""",
        """let q=channel()
const t=submit(q,buffer(1))
try {const x=q;q=channel();throw "aborted"} catch(e) {print(e,status(t))}
""",
    ]
    worker_cases(seed, out, host, stages[-1], "rebind", imports, [(body, "") for body in cases], production=True)
    print("Replaced leases, shared aliases and task slot cleanup verified")


def shared_bindings(seed, out, host, stages):
    imports = """import {buffer,borrowRead as share,borrowWrite as lock,write,read,release,close,state,tryClose} from "std.resource"
import {slot as channel,submit,pending,status,cancel,shutdown} from "std.task"
"""
    # The import must read the current value on every access. The module,
    # not its initializer or an importer, owns the replaceable binding.
    (out / "shared-pool.jx").write_text(imports + """export const source=buffer(1)
export let r=share(source)
export let q=channel()
export const ticket=submit(q,buffer(1))
export fn rotate(){r=share(buffer(1));q=channel();return status(ticket)}
export fn reset(){q=channel();return pending(q)}
export const spare=buffer(1)
export fn change(){r=share(spare);return read(r,0)}
""")
    use = """import {r as reader,q as endpoint,source,ticket,rotate,reset,change,spare} from "./shared-pool"
"""
    (out / "reader.jx").write_text(use + """export fn show(){print(reader,endpoint)}
export fn renew()=>rotate()
""")
    cases = [
        use + """print(read(reader,0),pending(endpoint),status(ticket))
print(rotate(),tryClose(source),pending(endpoint),status(ticket))
""",
        use + """{const old=endpoint;const a=[[reader]];print(rotate(),tryClose(source),read(a[0][0],0),pending(old))}
print(tryClose(source),status(ticket),pending(endpoint))
""",
        use + """{defer read(reader,0);defer shutdown(endpoint);print(rotate(),tryClose(source),status(ticket))}
print(tryClose(source),status(ticket))
""",
        use + """import {show,renew} from "./reader"
show()
print(renew(),tryClose(source),status(ticket))
show()
""",
        use + """fn trigger():i32 {print(rotate(),tryClose(source));return 0}
print(read(reader,trigger()),tryClose(source))
""",
        use + """write(lock(spare),0,42)
print(change(),read(reader,0),tryClose(source))
print(rotate(),tryClose(spare))
""",
        use + """{const endpoint=channel();print(pending(endpoint),reset(),status(ticket))}
print(pending(endpoint),status(ticket))
""",
        use + """const t=submit(endpoint,buffer(1))
print(status(t),pending(endpoint))
print(reset(),status(ticket),pending(endpoint))
""",
        use + """{const old=[endpoint,endpoint];reset();print(pending(old[0]),status(ticket),cancel(ticket))}
print(status(ticket),pending(endpoint))
""",
        use + """try {const old=reader;rotate();print(tryClose(source));throw "stop"} catch(e){print(e,tryClose(source))}
""",
        use + """interface Step {call(i:i32):i32}
const f=fn Step(i)=>read(reader,i)
print(f(0),rotate(),tryClose(source),f(0))
""",
        use + """fn keep(){const r=reader;return [r]}
const held=keep()
print(rotate(),tryClose(source),read(held[0],0),release(held[0]),tryClose(source))
""",
    ]
    worker_cases(seed, out, host, stages[-1], "shared", imports, [(body, "") for body in cases], production=True)
    callbacks = [
        """fn run(a,b){
    let r=share(a)
    const change=fn Step(i){r=share(b);return read(r,0)+i}
    print(change(4),tryClose(a),tryClose(b))
}
const a=buffer(1);const b=buffer(1)
run(a,b)
print(tryClose(b))
""",
        """fn run(b){
    let q=channel()
    const t=submit(q,b)
    const change=fn Step(i){q=channel();return i}
    print(change(3),status(t),pending(q))
}
run(buffer(1))
""",
        """fn run(a,b){
    let w=lock(a)
    const store=fn Step(i)=>write(w,0,i)
    const load=fn Step(i)=>read(w,i)
    print(store(3),load(0))
    w=lock(b)
    print(store(7),load(0),tryClose(a))
}
const b=buffer(1)
run(buffer(1),b)
print(read(share(b),0),tryClose(b))
""",
        """fn build(a):Step {
    let r=share(a)
    return fn Step(i){const v=read(r,0);r=share(buffer(1));return v+i}
}
const a=buffer(1)
write(lock(a),0,42)
const f=build(a)
print(tryClose(a),f(1),tryClose(a),f(2))
""",
        """fn build(a):Step {
    let r=share(buffer(1))
    const use=fn Step(i)=>read(r,i)
    r=share(a)
    return use
}
const a=buffer(1)
write(lock(a),0,14)
const f=build(a)
print(tryClose(a),f(0))
""",
        """fn run(a){
    let w=lock(a)
    const store=fn Step(i)=>write(w,0,i)
    print(store(7))
}
const a=buffer(1)
run(a)
print(read(share(a),0),tryClose(a))
""",
        """fn run(a){
    let r=share(a)
    const change=fn Step(i){r=share(buffer(1));return i}
    {const before=r;print(change(1),tryClose(a),read(before,0))}
    print(tryClose(a))
}
run(buffer(1))
""",
        """fn run(a){
    let w=lock(a)
    const swap=fn Step(i){w=lock(a);return i}
    try {swap(1)} catch(e) {print(e,write(w,0,9))}
}
const a=buffer(1)
run(a)
print(read(share(a),0),tryClose(a))
""",
        """fn run(a){
    let r=share(a)
    const f=fn Step(i){r=r;return read(r,0)+i}
    print(f(2),tryClose(a))
}
const a=buffer(1)
run(a)
print(tryClose(a))
""",
        """fn run(a,b){
    let r=share(a)
    const f=fn Step(i){r=share(b);return i}
    print(f(1))
    throw "exit"
}
const a=buffer(1);const b=buffer(1)
try {run(a,b)} catch(e) {print(e,tryClose(a),tryClose(b))}
""",
        """fn build(a):Step {
    let r=share(a)
    const f=fn Step(i)=>read(r,i)
    return fn Step(i)=>f(i)+1
}
const a=buffer(1)
write(lock(a),0,78)
const g=build(a)
print(tryClose(a),g(0))
""",
        """fn run(a){
    let q=channel()
    const send=fn Step(i){print(status(submit(q,a)));return i}
    const swap=fn Step(i){q=channel();return i}
    print(send(1),pending(q),swap(2),pending(q))
}
run(buffer(1))
""",
        """fn make(a):Step {
    let q=channel()
    const t=submit(q,a)
    return fn Step(i){print(status(t),pending(q));q=channel();print(status(t));return i}
}
const f=make(buffer(1))
print(f(9),f(10))
""",
        """fn run(a,b){
    let r=share(a)
    const change=fn Step(i){r=share(b);return i}
    {defer read(r,0);print(change(2),tryClose(a))}
    print(tryClose(a),tryClose(b))
}
const b=buffer(1)
run(buffer(1),b)
print(tryClose(b))
""",
        """fn run(a,b){
    let r=share(a)
    const outer=fn Step(i)=>read(r,i)
    {let r=share(b);const inner=fn Step(i)=>read(r,i);print(inner(0),outer(0))}
    print(tryClose(b),tryClose(a))
}
const a=buffer(1);const b=buffer(1)
write(lock(a),0,3);write(lock(b),0,8)
run(a,b)
print(tryClose(a))
""",
        """fn run(a){
    let r=share(a)
    const f=fn Step(i){r=share(buffer(1));return i}
    f(0)
    return r
}
const a=buffer(1)
const saved=run(a)
print(tryClose(a),read(saved,0),release(saved))
""",
    ]
    worker_cases(seed, out, host, stages[-1], "captured", imports + "interface Step {call(i:i32):i32}\n",
                 [(body, "") for body in callbacks], production=True)
    print("Live handle imports and shared callback cells verified")


def returned_handles(seed, out, host, stages):
    imports = """import {buffer,borrowRead as share,borrowWrite as lock,write,read,release,close,state,tryClose} from "std.resource"
import {slot,submit,pending,status,cancel,shutdown} from "std.task"
"""
    (out / "owner-lib.jx").write_text(imports + """export fn leases(b)=>[[share(b)]]
""")
    (out / "owner-callback.jx").write_text(imports + """export interface Step {call(i:i32):i32}
export fn make(b):Step {
    let r=share(b)
    return fn Step(i)=>read(r,i)
}
""")
    arrays = [
        """fn make(b)=>[[share(b)]]
const b=buffer(1)
{const a=make(b);const r=a[0][0];print(read(r,0),tryClose(b))}
print(tryClose(b))
""",
        """fn make(a,b)=>[share(a),share(b)]
const a=buffer(1);const b=buffer(1)
{const p=make(a,b);print(close(a),close(b),read(p[1],0))}
print(state(a),state(b))
""",
        """fn make(b){const r=lock(b);return [[r,r]]}
const b=buffer(1)
{const a=make(b);print(write(a[0][0],0,37),read(a[0][1],0))}
print(read(share(b),0),tryClose(b))
""",
        """fn make(b){const a=[[share(b)]];return a}
const b=buffer(1)
try {const a=make(b);print(tryClose(b));throw "stop"} catch(e){print(e,tryClose(b))}
""",
        """fn make()=>[[slot()]]
fn post(b){const q=make();const t=submit(q[0][0],b);print(status(t));return t}
print(status(post(buffer(1))))
""",
        """fn make(b)=>[share(b)]
const b=buffer(1)
print(make(b).length,tryClose(b))
""",
        """fn make(b)=>[share(b)]
fn pass(b){const a=make(b);return a}
const b=buffer(1)
const saved=pass(b)
print(tryClose(b),read(saved[0],0),release(saved[0]),tryClose(b))
""",
        """fn keep(r)=>[[r]]
const b=buffer(1)
const r=share(b)
{const a=keep(r);print(read(a[0][0],0))}
print(tryClose(b),release(r),tryClose(b))
""",
        """fn make(b)=>[lock(b)]
const b=buffer(1)
for i in 0..8 {
    const a=make(b)
    if i==0 {continue}
    write(a[0],0,i)
    if i==5 {break}
}
print(read(share(b),0),tryClose(b))
""",
        """import {leases as make} from "./owner-lib"
const b=buffer(1)
{const a=make(b);print(read(a[0][0],0))}
print(tryClose(b))
""",
        """fn make(b)=>share(b)
const b=buffer(1)
print(read(make(b),0),tryClose(b))
""",
        """fn make(b)=>[share(b)]
fn inspect(b){print(state(b));return 0}
const b=buffer(1)
{defer inspect(b);const a=make(b);close(b);defer inspect(b)}
""",
        """const b=buffer(1)
let saved=share(buffer(1))
fn save(r){saved=r;return r}
fn pack(x){const r=share(x);return [r,save(r)]}
{const a=pack(b);print(read(a[0],0))}
print(tryClose(b),read(saved,0),release(saved),tryClose(b))
""",
        """fn make(a,b)=>[[share(a),share(b)]]
const a=buffer(1);const b=buffer(1)
try {const list=make(a,b);print(close(a),close(b));throw "stop"} catch(e){print(e,state(a),state(b))}
""",
        """fn acquire(b)=>lock(b)
const b=buffer(1)
print(write(acquire(b),0,88),read(share(b),0),tryClose(b))
""",
        """fn make(b)=>[share(b)]
const b=buffer(1)
{const a=[make(b),make(b)];print(read(a[1][0],0),tryClose(b))}
print(tryClose(b))
""",
    ]
    worker_cases(seed, out, host, stages[-1], "owned-array", imports, [(body, "") for body in arrays], production=True)
    # A const array pattern releases leases no name selects at once, and
    # the rest at scope exit or when binding fails.
    destructured = [
        """fn make(b,d)=>[share(b),share(d)]
const e=buffer(1);const f=buffer(1)
{const [a]=make(e,f);print(read(a,0),tryClose(e),tryClose(f))}
print(tryClose(e))
""",
        """fn make(b,d)=>[share(b),share(d)]
const g=buffer(1);const h=buffer(1)
try {const [x,y,z]=make(g,h);print("wrong")}
catch(err){print(err,tryClose(g),tryClose(h))}
""",
        """fn make(b,d)=>[share(b),share(d)]
const e=buffer(1);const f=buffer(1)
for i in 0..3 {const [a]=make(e,f);const w=lock(f);print(i,read(a,0),state(f))}
print(tryClose(e),tryClose(f))
""",
        """fn nest(b,d)=>[[share(b)],[lock(d)]]
const e=buffer(1);const f=buffer(1)
{const [a]=nest(e,f);print(read(a[0],0),tryClose(e),tryClose(f))}
print(tryClose(e))
""",
        """const e=buffer(1);const f=buffer(1)
{const [a]=[share(e),lock(f)];print(read(a,0),tryClose(e),tryClose(f))}
print(tryClose(e))
""",
        """fn make(b,d)=>[share(b),share(d)]
const e=buffer(1);const f=buffer(1)
{const [a,c]=make(e,f);print(release(a),read(c,0),tryClose(e),tryClose(f))}
print(tryClose(e),tryClose(f))
""",
    ]
    worker_cases(seed, out, host, stages[-1], "destructured-array", imports,
                 [(body, "") for body in destructured], production=True)
    # A temporary lent to a reading parameter, including a destructuring
    # one, is released when the call returns or unwinds. A lent owner
    # still leaves with its scope.
    lent = [
        """fn make(b,d)=>[share(b),share(d)]
fn look([a,c]){print(read(a,0),read(c,0));return 0}
const e=buffer(1);const f=buffer(1)
look(make(e,f))
print(tryClose(e),tryClose(f))
""",
        """fn one(b)=>share(b)
fn look(a){return read(a,0)}
const e=buffer(1)
print(look(one(e)))
print(tryClose(e))
""",
        """fn make(b,d)=>[share(b),share(d)]
fn look([a,c]){print("in");throw "boom"}
const e=buffer(1);const f=buffer(1)
try {look(make(e,f))} catch(err){print(err,tryClose(e),tryClose(f))}
""",
        """fn pick(xs){return read(xs[1],0)}
const e=buffer(1);const f=buffer(1)
print(pick(xs: [share(e),share(f)]))
print(tryClose(e),tryClose(f))
""",
        """fn make(b,d)=>[share(b),share(d)]
fn pick(xs){return read(xs[0],0)}
const e=buffer(1);const f=buffer(1)
{const xs=make(e,f);print(pick(xs),tryClose(e))}
print(tryClose(e),tryClose(f))
""",
        """fn make(b,d)=>[share(b),share(d)]
fn look([a,c]){return read(a,0)+read(c,0)}
const e=buffer(1);const f=buffer(1)
for i in 0..3 {print(i,look(make(e,f)));const w=lock(f);print(state(f))}
print(tryClose(e),tryClose(f))
""",
    ]
    worker_cases(seed, out, host, stages[-1], "lent-array", imports,
                 [(body, "") for body in lent], production=True)
    # A lease or slot that a parameter default creates belongs to the callee.
    # It leaves on return or unwind, before the caller's handlers run. A
    # caller's argument and a returned default stay with the caller.
    defaults = [
        """fn f(b,l=share(b)):i32 => read(l,0)
const b=buffer(1)
print(f(b),tryClose(b))
const d=buffer(1)
const r=share(d)
print(f(d,r),tryClose(d),release(r),tryClose(d))
""",
        """fn later(){print("unexpected");return slot()}
fn f(b,l=share(b),n=read(l,2),s=later()):i32 {defer shutdown(s);return n}
const b=buffer(1)
try {print(f(b))} catch(e) {print(e,tryClose(b))}
""",
        """fn f(b,w=lock(b)):i32 {write(w,0,5);throw "body"}
const b=buffer(1)
try {print(f(b))} catch(e) {print(e,read(share(b),0),tryClose(b))}
""",
        """fn mk(b)=>share(b)
fn f(b,n:i32,l=mk(b)):i32 => n==0 ? read(l,0) : f(b,n-1)
const b=buffer(1)
print(f(b,4),tryClose(b))
""",
        """fn f(b,l=share(b)) => l
const b=buffer(1)
const k=f(b)
print(read(k,0),tryClose(b),release(k),tryClose(b))
""",
    ]
    worker_cases(seed, out, host, stages[-1], "default-param", imports,
                 [(body, "") for body in defaults], production=True)
    callbacks = [
        """fn make(b):Step {let r=share(b);return fn Step(i)=>read(r,i)}
const b=buffer(1)
{const f=make(b);print(f(0),tryClose(b))}
print(tryClose(b))
""",
        """fn make(b):Step {const w=lock(b);return fn Step(i)=>write(w,0,i)}
const b=buffer(1)
{const f=make(b);print(f(9),tryClose(b))}
print(read(share(b),0),tryClose(b))
""",
        """fn make(a,b):Step {
    let r=share(a)
    return fn Step(i){r=share(b);return read(r,i)}
}
const a=buffer(1);const b=buffer(1)
{const f=make(a,b);print(f(0),tryClose(a),tryClose(b))}
print(tryClose(b))
""",
        """fn make(b):Step {
    let r=share(b)
    const use=fn Step(i)=>read(r,i)
    return use
}
const b=buffer(1)
try {const f=make(b);print(f(0));throw "caught"} catch(e) {print(e,tryClose(b))}
""",
        """fn make(b):Step {let r=share(b);return fn Step(i)=>read(r,i)}
fn wrap(b):Step {const f=make(b);return fn Step(i)=>f(i)+1}
const b=buffer(1)
const g=wrap(b)
print(tryClose(b),g(0))
""",
        """fn make(b):Step {let r=share(b);return fn Step(i)=>read(r,i)}
const b=buffer(1)
{const f=make(b);const a=f;print(a(0),f(0))}
print(tryClose(b))
""",
        """fn make(a,b):Step {
    let x=share(a)
    let y=share(b)
    return fn Step(i)=>read(x,i)+read(y,i)
}
const a=buffer(1);const b=buffer(1)
{const f=make(a,b);print(f(0),tryClose(a),tryClose(b))}
print(tryClose(a),tryClose(b))
""",
        """fn make(b):Step {let r=share(b);return fn Step(i)=>read(r,i)}
const b=buffer(1)
for i in 0..4 {const f=make(b);print(f(0));if i==0 {continue};break}
print(tryClose(b))
""",
        """import {make as build,Step as ImportedStep} from "./owner-callback"
const b=buffer(1)
{const f=build(b);print(f.call(0),tryClose(b))}
print(tryClose(b))
""",
        """fn make(b):Step {let r=share(b);return fn Step(i)=>read(r,i)}
const a=buffer(1);const b=buffer(1)
{const x=make(a);{const y=make(b);print(x(0),y(0))};print(tryClose(a),tryClose(b))}
print(tryClose(a))
""",
        """fn make(b):Step {const a=[[share(b)]];return fn Step(i)=>read(a[0][0],i)}
const b=buffer(1)
{const f=make(b);print(f(0),tryClose(b))}
print(tryClose(b))
""",
        """fn make(b):Step {let a=[lock(b)];return fn Step(i)=>write(a[0],0,i)}
const b=buffer(1)
{const f=make(b);print(f(42),tryClose(b))}
print(read(share(b),0),tryClose(b))
""",
        """fn make(b):Step {const r=share(b);return fn Step(i)=>read(r,i)}
fn pass(b):Step {const f=make(b);return f}
const b=buffer(1)
const x=pass(b)
print(tryClose(b),x(0))
""",
        """fn make(b):Step {let r=share(b);return fn Step(i)=>read(r,i)}
fn wrap(b):Step {const f=make(b);const copy=f;return fn Step(i)=>copy(i)}
const b=buffer(1)
const y=wrap(b)
print(tryClose(b),y(0))
""",
    ]
    worker_cases(seed, out, host, stages[-1], "owned-callback", imports + "interface Step {call(i:i32):i32}\n",
                 [(body, "") for body in callbacks], production=True)
    print("Returned handle arrays and callback cleanup verified")


def branch_handles(seed, out, host, stages):
    imports = """import {buffer,borrowRead as share,borrowWrite as lock,write,read,release,close,state,tryClose} from "std.resource"
import {slot,submit,pending,status,cancel,shutdown} from "std.task"
"""
    (out / "branch-lib.jx").write_text(imports + """export fn pick(a,b,c){if c{return [share(a)]};return [share(b)]}
""")
    (out / "branch-depth.jx").write_text(imports + """export fn select(a,r,c){if c{return [[r]]}else{return [share(a)]}}
""")
    (out / "branch-borrow.jx").write_text("export fn wrap(r)=>[r]\n")
    buffers = """const a=buffer(1);const b=buffer(1)
"""
    # Exercise both exits on separate buffers. Retaining even one lease
    # keeps its buffer busy, so a successful read alone would miss the leak.
    pairs = [
        "fn make(a,b,c){if c{return [share(a)]};return [share(b)]}",
        "fn make(a,b,c){if c{return [lock(a)]}else{return [lock(b)]}}",
        "fn make(a,b,c)=>c?[share(a)]:[share(b)]",
        "fn make(a,b,c)=>[c?share(a):share(b)]",
        "fn make(a,b,c){const x=c?share(a):share(b);return [x]}",
        "fn make(a,b,c){if c{const x=share(a);return [x]};const y=[share(b)];return y}",
        "fn make(a,b,c){if c{return [share(a)]}else if !c{return [share(b)]}else{return [share(a)]}}",
        "fn make(a,b,c){if c{if c{return [share(a)]};return [share(b)]};return [share(b)]}",
        "fn make(a,b,c){if c{return [share(a)]};if !c{return [share(b)]};return [share(a)]}",
        "fn make(a,b,c){if c{return [lock(a)]};return [share(b)]}",
        'import {pick as make} from "./branch-lib"',
    ]
    arrays = [source + "\n" + buffers + """{const v=make(a,b,true);print(read(v[0],0),tryClose(a))}
{const v=make(a,b,false);print(read(v[0],0),tryClose(b))}
print(tryClose(a),tryClose(b))
""" for source in pairs]
    arrays += [
        """fn get(a,b,c)=>c?share(a):share(b)
""" + buffers + """print(read(get(a,b,true),0),read(get(a,b,false),0))
print(tryClose(a),tryClose(b))
""",
        """fn pick(a,b,c){if c{return [[share(a),share(b)]]};return [[share(b),share(a)]]}
""" + buffers + """try {const v=pick(a,b,false);print(close(a),close(b));throw "stop"} catch(e){print(e,state(a),state(b))}
""",
        """fn pick(a,b,c)=>[[c?lock(a):lock(b)]]
""" + buffers + """for i in 0..8 {
    const v=pick(a,b,i%2==0)
    if i==2 {continue}
    write(v[0][0],0,i)
    if i==5 {break}
}
print(read(share(a),0),read(share(b),0),tryClose(a),tryClose(b))
""",
        """fn make(c){if c{return [slot()]};const q=slot();return [q]}
fn post(c){const v=make(c);return submit(v[0],buffer(1))}
print(status(post(true)),status(post(false)))
""",
        """fn make(a,b,c){if c{return [share(a)]};return [share(b)]}
""" + buffers + """print(make(a,b,false).length,tryClose(b))
""",
        """fn pick(a,r,c){if c{return [share(a),r]};return [lock(a),r]}
""" + buffers + """const r=share(b)
{const v=pick(a,r,false);print(write(v[0],0,5),read(v[1],0))}
print(tryClose(a),tryClose(b),release(r),tryClose(b))
""",
        # A borrowed result must remain live even when a different arm
        # creates its own lease, or stores it at a different offset.
        """fn pick(a,r,c){if c{return [share(a)]};return [r]}
""" + buffers + """const r=share(b)
{const v=pick(a,r,false);print(read(v[0],0))}
print(tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """fn pick(a,r,c)=>c?[share(a),r]:[r,share(a)]
""" + buffers + """const r=share(b)
{const v=pick(a,r,false);print(read(v[0],0),release(v[1]))}
print(tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """fn pick(a,b,c){if c{return [share(a)]};return [share(b)]}
""" + buffers + """let saved=share(buffer(1))
{const v=pick(a,b,true);saved=v[0]}
print(tryClose(a),read(saved,0),release(saved),tryClose(a))
""",
        """fn pick(a,b,c){if c{return [share(a)]};return [share(b)]}
fn pass(a,b){const v=pick(a,b,false);return v}
""" + buffers + """const v=pass(a,b)
print(tryClose(b),read(v[0],0),release(v[0]),tryClose(b))
""",
        """let saved=share(buffer(1))
fn save(r){saved=r;return true}
fn pick(a){const x=share(a);return save(x)?[x]:[x]}
""" + buffers + """{const v=pick(a);print(read(v[0],0))}
print(tryClose(a),read(saved,0),release(saved),tryClose(a))
""",
        """fn pick(a,b,c){if c{return [[share(a)]]}else{return [[share(b)]]}}
""" + buffers + """{const v=pick(a,b,true);const r=v[0][0];print(read(r,0),tryClose(a))}
print(tryClose(a))
""",
        """fn pick(a,b,c){if c{return [share(a)]};return [share(b)]}
fn inspect(a){print(state(a));return 0}
""" + buffers + """{defer inspect(a);const v=pick(a,b,true);close(a);defer inspect(a)}
""",
        """fn pick(a,b,c)=>c?[share(a)]:[share(b)]
""" + buffers + """{const v=[pick(a,b,true),pick(a,b,false)];print(read(v[1][0],0))}
print(tryClose(a),tryClose(b))
""",
        """fn pick(a,b,i)=>i==0?[share(a)]:i==1?[share(b)]:[lock(a)]
""" + buffers + """for i in 0..3 {const v=pick(a,b,i);print(read(v[0],0))}
print(tryClose(a),tryClose(b))
""",
        """fn pick(a,r,c)=>[[c?share(a):r]]
""" + buffers + """const r=share(b)
{const v=pick(a,r,false);print(read(v[0][0],0))}
print(tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """fn pick(a,r,c){if c{return [[share(a)]]};return [r]}
""" + buffers + """const r=share(b)
{const v=pick(a,r,true);print(read(v[0][0],0),tryClose(a))}
{const v=pick(a,r,false);print(read(v[0],0),tryClose(a),tryClose(b))}
print(tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """import {select as pick} from "./branch-depth"
""" + buffers + """const r=share(b)
{const v=pick(c:true,r:r,a:a);print(read(v[0][0],0),tryClose(b))}
{const v=pick(r:r,a:a,c:false);print(read(v[0],0),tryClose(a))}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """fn pick(a,r,c){if c{return [[share(a)]]};return [r]}
""" + buffers + """const r=share(b)
for i in 0..4 {
    const c=i%2==0
    const v=pick(a,r,c)
    if c {print(read(v[0][0],0),tryClose(a))} else {print(read(v[0],0),tryClose(b))}
    try {print(v[0].length)} catch(e){print(e)}
}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """import {select as pick} from "./branch-depth"
fn relay(c,a,r)=>pick(a,r,c)
fn wrap(r,c,a){return relay(c,a,r)}
fn trace(c){print("flag",c);return c}
""" + buffers + """const r=share(b)
{const v=wrap(c:trace(true),a:a,r:r);print(read(v[0][0],0),tryClose(b))}
{const v=wrap(a:a,r:r,c:trace(false));print(read(v[0],0),tryClose(a))}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        # Cleanup must use the condition at the call, even after reassignment.
        """fn pick(a,b,c){if c{return [[share(a)]]}else{return [share(b)]}}
""" + buffers + """let deep=true
{const v=pick(a,b,deep);deep=false;print(read(v[0][0],0),tryClose(a))}
{const v=pick(a,b,deep);deep=true;print(read(v[0],0),tryClose(b))}
print(tryClose(a),tryClose(b))
""",
        """import {select as pick} from "./branch-depth"
fn flip(a,r,c)=>pick(c:!c,r:r,a:a)
fn wrap(r,c,a){const v=flip(a,r,c);return v}
""" + buffers + """const r=share(b)
{const v=wrap(c:true,a:a,r:r);print(read(v[0],0),tryClose(a))}
{const v=wrap(a:a,r:r,c:false);print(read(v[0][0],0),tryClose(b))}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """fn pick(a,r,c){if c{return [[share(a)]]};return [r]}
fn trace(c){print("select",c);return c}
fn relay(a,r,c)=>pick(a,r,trace(c))
fn owned(a,r)=>relay(a,r,true)
fn borrowed(a,r)=>relay(a,r,false)
""" + buffers + """const r=share(b)
{const v=borrowed(a,r);print(read(v[0],0),tryClose(b))}
{const v=owned(a,r);print(read(v[0][0],0),tryClose(a))}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """fn pick(a,r,c){if c{return [[share(a)]]};return [r]}
fn relay(a,r,c,flip){if flip{return pick(a,r,!c)};return pick(a,r,c)}
""" + buffers + """const r=share(b)
{const v=relay(a,r,false,true);print(read(v[0][0],0),tryClose(a))}
{const v=relay(a,r,false,false);print(read(v[0],0),tryClose(b))}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        # Each exit calls the same factory at a different literal specialization.
        """fn pick(a,r,c){if c{return [[share(a)]]};return [r]}
fn relay(a,r,c){if c{return pick(a,r,true)};return pick(a,r,false)}
fn choose(a,r,c)=>c?pick(a,r,true):pick(a,r,false)
""" + buffers + """const r=share(b)
for i in 0..2 {
    const c=i==0
    const x=relay(a,r,c)
    const y=choose(a,r,c)
    if c {print(read(x[0][0],0),read(y[0][0],0),tryClose(a))}
    else {print(read(x[0],0),read(y[0],0),tryClose(b))}
}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        # The fixed resource arguments precede the spread. Empty spreads
        # still select defaults and an oversized suffix must not enter pick.
        """fn pick(a,r,c){if c{return [[share(a)]]};return [r]}
fn relay(a,r,c=false)=>pick(a,r,...[c])
""" + buffers + """const r=share(b)
{const v=relay(a,r,...[]);print(read(v[0],0))}
{const v=relay(a,r,...[true]);print(read(v[0][0],0),tryClose(a))}
try {const v=pick(a,r,...[true,false]);print("wrong")} catch(e){
    if e!="wrong argument count for 'pick'" {print("wrong")}
}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        # An indexed lease that escapes into an outer binding stays live.
        """fn pick(a,r,c){if c{return [[share(a)]]};return [r]}
fn relay(a,r,c)=>pick(a,r,!c)
""" + buffers + """const r=share(b)
let saved=share(buffer(1))
{const v=relay(a,r,false);saved=v[0][0]}
print(tryClose(a),read(saved,0),release(saved))
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        # Reading a temporary projection must clean its root before the
        # next call. Repeated writes expose even one lingering read lease.
        """fn pick(a,r,c){if c{return [[share(a)]]};return [r]}
fn relay(a,r,c)=>pick(a,r,!c)
""" + buffers + """const r=share(b)
for i in 0..16 {
    {const w=lock(a);write(w,0,i)}
    if read(relay(a,r,false)[0][0],0)!=i {print("wrong")}
}
try {print(read(relay(a,r,false)[1][0],0))} catch(e){print(e)}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """fn inspect(n,x,...tail){print(n,read(x,0),tail.length)}
fn consume(x,n=5,...tail){print(read(x,0),n,tail.length)}
fn pick(a,r,c){if c{return [[share(a)]]};return [r]}
fn relay(a,r,c)=>pick(a,r,!c)
""" + buffers + """const r=share(b)
inspect(7,r,...[1,2,3])
inspect(7,r,1,2,3)
{defer consume(r);defer consume(r,1,2,3)}
{defer consume(r,...[1,2,3]);defer consume(r,...[]);print("ready")}
{const v=relay(a,r,false);print(read(v[0][0],0))}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
    ]
    # The same depth can mean an owned or a borrowed lease depending on
    # which factory was called. Exercise every combination in each relay.
    factories = """fn left(a,r,c){if c{return [[share(a)]]};return [r]}
fn right(a,r,c){if c{return [[r]]};return [share(a)]}
"""
    routes = [
        """fn relay(a,r,c,x){if x{return left(a,r,c)};return right(a,r,c)}
""",
        """fn trace(label,c){print(label,c);return c}
fn relay(a,r,c,x)=>trace("route",x)?left(a,r,trace("left",c)):right(a,r,trace("right",c))
""",
        """fn pick(a,r,c,x){if x{const v=left(a,r,c);return v};const w=right(a,r,c);return w}
fn relay(a,r,c,x){const v=pick(a,r,c,x);const alias=v;return alias}
""",
    ]
    arrays += [factories + route + buffers + """write(lock(a),0,7)
write(lock(b),0,9)
const r=share(b)
{const v=relay(a,r,true,true);print(read(v[0][0],0),tryClose(a))}
{const v=relay(a,r,true,false);print(read(v[0][0],0),tryClose(b))}
{const v=relay(a,r,false,true);print(read(v[0],0),tryClose(b))}
{const v=relay(a,r,false,false);print(read(v[0],0),tryClose(a))}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""" for route in routes]
    arrays += [
        # The private adapter must preserve the omitted argument, and
        # only the selected factory can run its default expression.
        """fn trace(){print("default");return 1}
fn make(a,n=trace())=>[share(a)]
fn pick(a,r,c){if c{return [[share(a)]]};return [r]}
fn relay(a,r,c,x)=>x?pick(a,r,c):make(a)
""" + buffers + """const r=share(b)
{const v=relay(a,r,true,true);print(read(v[0][0],0))}
{const v=relay(a,r,false,true);print(read(v[0],0))}
{const v=relay(a,r,false,false);print(read(v[0],0))}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        # Resolve wrappers declared later and use the imported factory's
        # cleanup even when a projection throws during argument evaluation.
        """import {select as right} from "./branch-depth"
fn relay(a,r,c,x)=>x?wrap(a,r,c):pass(a,r,c)
fn wrap(a,r,c)=>left(a,r,c)
fn pass(a,r,c)=>right(a,r,c)
fn left(a,r,c){if c{return [[share(a)]]};return [r]}
""" + buffers + """const r=share(b)
print(read(relay(a,r,true,true)[0][0],0))
try {print(read(relay(a,r,false,false)[1],0))}catch(e){print(e)}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        factories + routes[0] + buffers + """const r=share(b)
let saved=share(buffer(1))
{const v=relay(a,r,true,true);saved=v[0][0]}
print(tryClose(a),read(saved,0),release(saved))
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """fn one(a)=>[share(a)]
fn two(a)=>[[share(a)]]
fn relay(a,c)=>c?one(a):two(a)
""" + buffers + """{const v=relay(a,true);print(read(v[0],0))}
{const v=relay(b,false);print(read(v[0][0],0))}
print(tryClose(a),tryClose(b))
""",
        """import {wrap as bare} from "./branch-borrow"
fn fresh(a)=>[[share(a)]]
fn relay(a,r,c){if c{return fresh(a)};return bare(r)}
""" + buffers + """const r=share(b)
{const v=relay(a,r,true);print(read(v[0][0],0),tryClose(a))}
{const v=relay(a,r,false);print(read(v[0],0),tryClose(a),tryClose(b))}
print(tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """fn bare(r)=>[[r]]
fn fresh(a)=>[share(a)]
fn relay(a,r,c)=>c?bare(r):fresh(a)
""" + buffers + """const r=share(b)
{const v=relay(a,r,true);print(read(v[0][0],0),tryClose(b))}
{const v=relay(a,r,false);print(read(v[0],0),tryClose(a))}
print(tryClose(a),tryClose(b),read(r,0),release(r),tryClose(b))
""",
        # Equal depths still need different cleanup through local aliases.
        """fn bare(r)=>[[r]]
fn fresh(a)=>[[share(a)]]
fn pick(a,r,c){if c{const v=bare(r);return v};const w=fresh(a);return w}
fn relay(a,r,c){const v=pick(a,r,c);const alias=v;return alias}
""" + buffers + """const r=share(b)
{const v=relay(a,r,false);print(read(v[0][0],0),tryClose(a))}
{const v=relay(a,r,true);print(read(v[0][0],0),tryClose(a),tryClose(b))}
print(tryClose(b),read(r,0),release(r),tryClose(b))
""",
    ]
    worker_cases(seed, out, host, stages[-1], "branch-array", imports, [(body, "") for body in arrays], production=True)
    makers = [
        "if c{const r=share(a);return fn Step(i)=>read(r,i)};const r=share(b);return fn Step(i)=>read(r,i)",
        "if c{let r=share(a);return fn Step(i)=>read(r,i)}else{let r=share(b);return fn Step(i)=>read(r,i)}",
        "if c{const r=share(a);const f=fn Step(i)=>read(r,i);return f};const x=share(b);return fn Step(i)=>read(x,i)",
        "if c{const x=[[share(a)]];return fn Step(i)=>read(x[0][0],i)};const y=[[share(b)]];return fn Step(i)=>read(y[0][0],i)",
        "const r=share(a);return c?fn Step(i)=>read(r,i):fn Step(i)=>read(r,i)+1",
    ]
    callbacks = ["fn make(a,b,c):Step {" + body + "}\n" + buffers + """{const f=make(a,b,true);print(f(0))}
{const g=make(a,b,false);print(g(0))}
print(tryClose(a),tryClose(b))
""" for body in makers]
    callbacks += [
        """fn make(a,b,c):Step {
    if c{let r=share(a);return fn Step(i){r=share(b);return read(r,i)}}
    let r=share(b);return fn Step(i){r=share(a);return read(r,i)}
}
""" + buffers + """try {const f=make(a,b,false);print(f(0),tryClose(b));throw "stop"} catch(e){print(e,tryClose(a))}
""",
        """fn make(a,b,c):Step {
    if c{const r=share(a);return fn Step(i)=>read(r,i)}
    const r=share(b);return fn Step(i)=>read(r,i)
}
fn wrap(a,b):Step {const f=make(a,b,true);return fn Step(i)=>f(i)+1}
""" + buffers + """const g=wrap(a,b)
print(tryClose(a),g(0))
""",
        """fn make(a,r,c):Step {
    if c{const x=share(a);return fn Step(i)=>read(x,i)}
    return fn Step(i)=>read(r,i)
}
""" + buffers + """const r=share(b)
{const f=make(a,r,false);print(f(0))}
print(tryClose(b),read(r,0),release(r),tryClose(b))
""",
    ]
    callbacks.append("""fn one(x):Step {const q=share(x);return fn Step(i)=>read(q,i)}
fn two(x):Step {const rs=[share(x)];return fn Step(i)=>read(rs[0],i)}
fn wrap(a,b,c):Step {if c{return one(a)};return two(b)}
""" + buffers + """{const f=wrap(a,b,true);print(f(0),tryClose(a))}
{const f=wrap(a,b,false);print(f(0),tryClose(b))}
print(tryClose(a),tryClose(b))
""")
    worker_cases(seed, out, host, stages[-1], "branch-callback", imports + "interface Step {call(i:i32):i32}\n",
                 [(body, "") for body in callbacks], production=True)
    print("Branch return cleanup and borrowed alternatives verified")


def lambda_expressions(seed, out, host, stages):
    (out / "lambda-lib.jx").write_text("""export fn apply(f,x)=>f(x)
export fn shift(n)=>x=>x+n
""")
    (out / "lambda-nested-lib.jx").write_text("export fn add(x)=>y=>z=>x+y+z\n")
    cases = [
        "const f=x=>x+1\nprint(f(2),f.call(3),f)",
        "const sum=(a,b)=>a+b\nprint(sum(2,3),sum(b:5,a:7))",
        "const answer=()=>42\nprint(answer())",
        "const abs=(x:i32)=>{if x<0{return -x};return x}\nprint(abs(-4),abs(7))",
        "const f=(x)=>\n x*2+1\nprint(f(2))",
        "print((x=>x+1)(3),((a,b)=>a*b)(3,4),(()=>5)())",
        "fn apply(f,x)=>f(x)\nprint(apply(v=>v*3,4),apply(n=>n-1,7))",
        "fn add(n)=>x=>x+n\nprint(add(2)(3))",
        "fn counter(n)=>x=>{n+=x;return n}\nconst f=counter(1);const g=counter(20)\nprint(f(3),f(4),g(1))",
        "fn run(n){let x=n;const add=i=>{x+=i;return x};const get=()=>x;return add(2)+get()}\nprint(run(3))",
        "const f=x=>x*2;const g=f\nprint(g(3),g==f)",
        "const x=9;const f=x=>x+1\nprint(x,f(1))",
        "fn legacy()=>{x:7}\nconst f=x=>({x:x+1})\nprint(legacy().x,f(4).x)",
        "const f=x=>x>1?x:0\nprint(f(0),f(3),(1+2)*4)",
        "const f=x=>{if x==0{throw \"zero\"};return 12/x}\ntry {print(f(0))} catch(e){print(e)}\nprint(f(3))",
        "fn run(n){const twice=i=>i*2;const f=x=>twice(x)+n;return f(3)}\nprint(run(1))",
        "interface Step {call(x:i32):i32}\nconst old=fn Step(x)=>x+1;const f=x=>old(x)*2\nprint(f(2))",
        "import {apply as run,shift} from \"./lambda-lib\"\nprint(run(n=>n+2,9),shift(4)(2))",
        "const f=(x:string)=>x+\"!\"\nprint(f(\"你好\"))",
        "fn apply(f,x)=>f.call(x)\nprint(apply((x:i32)=>{return x+3},4))",
        """import {buffer,borrowRead as share,read,tryClose} from "std.resource"
fn make(b){const r=share(b);return i=>read(r,i)}
const b=buffer(1)
{const f=make(b);print(f(0),tryClose(b))}
print(tryClose(b))
""",
        """import {buffer,borrowRead as share,read,tryClose} from "std.resource"
fn make(b){const r=[share(b)];return i=>read(r[0],i)}
fn relay(b)=>make(b)
const b=buffer(1)
try {const f=relay(b);print(f.call(0));throw "exit"} catch(e){print(e,tryClose(b))}
""",
        "const add=x=>y=>x+y\nprint(add(2)(3),(x=>y=>x+y)(4)(5))",
        "const add=x=>y=>x+y\nconst plus=add(7)\nprint(plus(3),plus.call(5))",
        """const make=n=>{
    let total=n
    const add=v=>{total+=v;return total}
    total++
    return add
}
const a=make(1)
const b=make(10)
print(a(2),a(3),b(1))
""",
        """fn counters(total){
    const scale=step=>n=>{total+=step*n;return total}
    const first=scale(2)
    const second=scale(3)
    print(first(4),second(5),total)
    return total
}
counters(1)
""",
        "const pick=x=>x=>x+1\nprint(pick(9)(3))",
        "const sum=x=>y=>z=>x+y+z\nprint(sum(1)(2)(3))",
        "const add=x=>y=>x+y;const alias=add;const plus=alias(1)\nprint(plus(3),add.call(2)(3))",
        """import {add as make} from "./lambda-nested-lib"
const f=make(2)
const g=f.call(3)
print(g.call(4),make(2)(3)(5))
""",
        """const make=x=>y=>z=>{x+=z;y+=x;return y}
const outer=make(1)
const inner=outer(5)
const other=outer(2)
print(inner(3),inner(5),other(1))
""",
        """import {buffer,borrowRead,tryClose,read} from "std.resource"
fn make(b){const r=borrowRead(b);return x=>y=>read(r,x)+y}
const b=buffer(1)
{const f=make(b);print(f(0)(3),tryClose(b))}
print(tryClose(b))
""",
        # Calling the outer closure transfers the lease to a different
        # capture slot in the returned closure. It must survive relay.
        """import {buffer,borrowRead,tryClose,read} from "std.resource"
fn make(b){const r=borrowRead(b);return x=>y=>x+read(r,0)+y}
fn relay(b){const f=make(b);return f(1)}
const b=buffer(1)
{const g=relay(b);print(g.call(3),tryClose(b))}
print(tryClose(b))
""",
        """const make=(n:i32)=>{
    let t:i32=n
    const add=(k:i32)=>{t+=k;return t}
    const dec=(k:i32)=>{t-=k;return t}
    return [add,dec]
}
const fs=make(5)
print(fs[0].call(2),fs[1].call(1))
""",
        """const f=x=>x+1;const g=x=>x*2
const fs=[f,g];const alias=fs
let cursor=0
fn next(){const i=cursor;cursor++;return i}
fn arg(){print("arg",cursor);return 4}
print(alias[next()].call(arg()),fs[next()].call(arg()),cursor)
""",
        """const fs=[(x,y)=>x-y,(x,y)=>x+y]
for i in 0..2 {
    const h=fs[i]
    print(h.call(y:2,x:9))
}
""",
        """const fs=[x=>x+1,x=>x*2]
fn arg(){print("late");return 4}
for i in [-1,2] {
    try {print(fs[i].call(arg()))} catch(e){print(e)}
}
print(fs[1].call(5))
""",
        """const fs=[x=>x+1,y=>y*3]
const alias=fs
alias[0]=z=>z-2
print(fs[0].call(5),alias[1].call(4))
const other=[x=>x*2,y=>y-3]
alias[1]=other[0]
print(fs[1].call(5))
""",
        """const a=(x:i32)=>x+1;const b=(y:i32)=>y*3
const fs=[a,b];const other=[b,a]
fs[0]=42;print(fs[0],other[1].call(5))
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b){const r=borrowRead(b);return [x=>read(r,0)+x,y=>read(r,0)+y*2]}
const b=buffer(1)
{const fs=make(b);print(fs[0].call(3),fs[1].call(4),tryClose(b))}
print(tryClose(b))
""",
        """const fs=[x=>x+x,y=>y+y]
print(fs[0].call(2),fs[1].call("a"))
""",
        """const a=x=>x+1;const b=y=>y*3;const fs=[a,b]
print(a==fs[0],a==fs[1],fs,fs[0].call(7))
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b){
    const r=borrowRead(b)
    const a=x=>read(r,0)+x
    const c=y=>read(r,0)+y*2
    return [a,c]
}
const b=buffer(1)
{const fs=make(b);print(fs[0].call(3),fs[1].call(4),tryClose(b))}
print(tryClose(b))
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b){
    const r=borrowRead(b)
    const a=x=>read(r,0)+x
    const c=y=>read(r,0)+y*2
    const fs=[c,a]
    return fs
}
const b=buffer(1)
try {const fs=make(b);print(fs[0].call(3),fs[1].call(4),tryClose(b));throw "exit"}
catch(e){print(e,tryClose(b))}
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b){const r=borrowRead(b);const a=x=>read(r,0)+x;return [a,a]}
const b=buffer(1)
{const fs=make(b);print(fs[0]==fs[1],fs[0].call(3),fs[1].call(4),tryClose(b))}
print(tryClose(b))
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,d){
    const r=borrowRead(b);const s=borrowRead(d)
    const a=x=>read(r,0)+x
    const c=y=>read(s,0)+y*2
    return [a,c]
}
const b=buffer(1);const d=buffer(1)
{const fs=make(b,d);print(fs[0].call(3),fs[1].call(4),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        """import {buffer,borrowRead,read,release,tryClose} from "std.resource"
fn make(b,s){
    const r=borrowRead(b)
    const a=x=>read(r,0)+x
    const c=y=>read(s,0)+y*2
    return [c,a]
}
const b=buffer(1);const d=buffer(1);const s=borrowRead(d)
{const fs=make(b,s);print(fs[0].call(3),fs[1].call(4),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d),read(s,0),release(s),tryClose(d))
""",
        """const fs=[(x,y)=>x-y,(y,x)=>10*x+y]
fn tag(n){print(n);return n}
for i in 0..2 {print(fs[tag(i)].call(y:tag(2),x:tag(9)))}
""",
        """const fs=[(x:i32,y:string)=>x+y.length,(y:string,x:i32)=>x-y.length]
for i in 0..2 {
    const h=fs[i]
    print(h.call(x:10,y:"abc"),h.call(y:"ab",x:5))
}
""",
        """const fs=[(z,x,y)=>z+x-y,(z,y,x)=>z-x+y]
for i in 0..2 {print(fs[i].call(10,y:3,x:5),fs[i].call(10,3,5))}
""",
        """const fs=[x=>12/x,y=>y*3,x=>x>2,x=>"v"+String(x),x=>i64(x)]
for i in 0..5 {print(fs[i].call(5))}
""",
        """const fs=[(x,y)=>x-y,(y,x)=>"sum"+String(x+y)]
fn at(i)=>fs[i].call(y:3,x:5)
for i in 0..2 {print(at(i))}
""",
        """const fs=[x=>x,y=>i64(y)]
for i in 0..2 {
    try {print(fs[i].call(2147483647)+1)} catch(e){print(e)}
}
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b){
    const r=borrowRead(b)
    const a=x=>read(r,0)+x
    const alias=a
    const fs=[alias,y=>read(r,0)+y*2]
    const out=fs
    return out
}
const b=buffer(1)
{const fs=make(b);print(fs[0].call(3),fs[1].call(4),tryClose(b))}
print(tryClose(b))
""",
    ]
    shared = """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b){
    const r=borrowRead(b)
    const a=x=>read(r,0)+x
    const c=y=>read(r,0)+y*2
    return [a,c]
}
const b=buffer(1)
"""
    cases += [
        shared + """{const fs=make(b);fs[0]=fs[1];print(fs[0].call(3),fs[1].call(4),tryClose(b))}
print(tryClose(b))
""",
        shared + """try {
    const fs=make(b);const alias=fs
    alias[1]=fs[0]
    print(alias[0].call(3),fs[1].call(4),tryClose(b))
    throw "exit"
} catch(e){print(e,tryClose(b))}
""",
        shared + """fn index(i){print("index",i);return i}
{
    const fs=make(b);const alias=fs
    fs[index(0)]=alias[index(1)]
    print(alias[0].call(3),fs[1].call(4),tryClose(b))
}
print(tryClose(b))
""",
        shared + """try {
    const fs=make(b)
    fs[0]=fs[1]
    print(fs[0].call(3),tryClose(b))
    fs[2]=fs[1]
} catch(e){print(e,tryClose(b))}
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b){
    const r=borrowRead(b);const n=10
    const a=x=>read(r,0)+x
    const c=y=>n+read(r,0)+y*2
    return [a,c]
}
const b=buffer(1)
{const fs=make(b);fs[0]=fs[1];print(fs[0].call(3),fs[1].call(4),tryClose(b))}
print(tryClose(b))
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,d){
    const r=borrowRead(b);const s=borrowRead(d)
    const a=x=>read(r,0)+x
    const c=y=>read(s,0)+y*2
    return [a,c]
}
const b=buffer(1);const d=buffer(1)
{
    const fs=make(b,d)
    print(tryClose(b),tryClose(d))
    fs[0]=fs[1]
    print(fs[0].call(3),fs[1].call(4),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,d){
    const r=borrowRead(b);const s=borrowRead(d)
    const a=x=>read(r,0)+x
    const c=y=>read(s,0)+y*2
    return [a,c,a]
}
const b=buffer(1);const d=buffer(1)
try {
    const fs=make(b,d);const alias=fs
    fs[0]=alias[1]
    print(fs[2].call(3),tryClose(b),tryClose(d))
    alias[2]=fs[1]
    print(tryClose(b),tryClose(d))
    fs[0]=fs[3]
} catch(e){print(e,tryClose(b),tryClose(d))}
""",
        """const fs=[x=>[x,x+1],x=>["a","v"+String(x),"c"]]
for i in 0..2 {
    const a=fs[i].call(7)
    print(a.length,a[i],a)
}
""",
        """const fs=[x=>[x],y=>y*3]
for i in 0..2 {print(fs[i].call(7))}
""",
        """class A(value:i32)
class B(flag:bool,value:string)
const fs=[x=>A(x),x=>B(true,String(x)+"!")]
for i in 0..2 {print(fs[i].call(4).value)}
""",
        """class Box(v:i32)
const fs=[x=>Box(x),x=>({flag:true,v:"hi"})]
for i in 0..2 {
    const a=fs[i].call(7);const alias=a
    print(a.v)
    alias.v=10+i
    print(a.v)
}
""",
        """const fs=[x=>[x,x+1],x=>["v"+String(x),"b"]]
for i in 0..2 {
    const a=fs[i].call(3);const alias=a
    alias[i]=alias[1-i]
    print(a)
}
""",
        """const fs=[(x,y)=>[[x,y]],(y,x)=>[[x,y,x+y]]]
for i in 0..2 {print(fs[i].call(y:3,x:5)[0][1+i])}
""",
    ]
    independent = """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,d){
    const r=borrowRead(b);const s=borrowRead(d)
    const a=x=>read(r,0)+x
    const c=y=>read(s,0)+y*2
    return [a,c]
}
const b=buffer(1);const d=buffer(1)
"""
    pairs = independent + """const e=buffer(1);const f=buffer(1)
"""
    cases += [
        pairs + """{
    const fs=make(b,d);const gs=make(e,f)
    fs[0]=gs[1]
    print(fs[0].call(3),tryClose(b),tryClose(f))
    gs[1]=fs[1]
    print(fs[0].call(4),tryClose(d),tryClose(f))
    fs[0]=gs[0]
    print(fs[0].call(5),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        pairs + """{
    const fs=make(b,d);const gs=make(e,f)
    const left=fs;const right=gs
    right[0]=left[1]
    fs[1]=gs[0]
    left[1]=right[1]
    print(gs[0].call(4),tryClose(d),tryClose(e),tryClose(f))
    gs[0]=fs[0]
    print(right[0].call(5),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        pairs + """try {
    const fs=make(b,d);const gs=make(e,f)
    gs[0]=fs[1]
    fs[1]=gs[1]
    print(gs[0].call(4),tryClose(d),tryClose(e))
    fs[0]=gs[2]
} catch(err){print(err,tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
""",
        independent + """{
    const fs=make(b,d)
    const saved=fs[0]
    fs[0]=fs[1]
    print(saved.call(3),fs[0].call(4),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const fs=make(b,d);const gs=make(e,f)
    const alias=gs
    const saved=alias[1]
    fs[0]=gs[1]
    alias[1]=fs[1]
    fs[0]=gs[0]
    print(saved.call(3),fs[0].call(4),tryClose(b),tryClose(f))
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        independent + """fn index(){print("index");return 1}
try {
    const fs=make(b,d)
    const saved=fs[index()]
    fs[1]=fs[0]
    print(saved.call(4),fs[1].call(3),tryClose(b),tryClose(d))
    throw "exit"
} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """{
    const fs=make(b,d)
    {
        const saved=fs[0]
        fs[0]=fs[1]
        print(saved.call(3),fs[0].call(4),tryClose(b),tryClose(d))
    }
    print(fs[0].call(5),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        pairs + """fn pass(b,d)=>make(b,d)
fn relay(b,d){const a=pass(b,d);return a}
{
    const fs=make(b,d);const gs=relay(e,f)
    {
        const keep=fs[0];const second=keep
        fs[0]=gs[1];gs[0]=second
        print(second.call(1),gs[0].call(2),tryClose(b),tryClose(e))
    }
    print(gs[0].call(3),tryClose(b))
    gs[0]=fs[1]
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        independent + """{
    const fs=make(b,d)
    for i in 0..3 {
        try {
            const a=fs[i]
            fs[0]=fs[1]
            print(a.call(4),tryClose(b))
        } catch(err){print(err)}
    }
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn get(b,d,i){const fs=make(b,d);return fs[i]}
{const h=get(b,d,1);print(h.call(3),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn get(b,d,i){const fs=make(b,d);return fs[i]}
try {const h=get(b,d,2);print(h.call(3))} catch(e){print(e,tryClose(b),tryClose(d))}
""",
        independent + """fn get(b,d,i){const fs=make(b,d);const g=fs[i];fs[0]=fs[1];return g}
fn relay(d,b,i)=>get(b,d,i)
try {
    const h=relay(d,b,0)
    print(h.call(2),tryClose(b),tryClose(d))
    throw "stop"
} catch(e){print(e,tryClose(b),tryClose(d))}
""",
        independent + """fn get(b,d,i){const fs=make(b,d);fs[0]=fs[1];return fs[i]}
{const h=get(b,d,0);print(h.call(3),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,d){
    const r=borrowRead(b);const s=borrowRead(d)
    const a=x=>read(r,0)+read(s,0)+x
    const c=y=>read(s,0)+y*2
    return [a,c]
}
fn get(b,d){const fs=make(b,d);const saved=fs[0];fs[0]=fs[1];return saved}
const b=buffer(1);const d=buffer(1)
{const h=get(b,d);print(h.call(1),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
    ]
    cases += [
        independent + """{
    const fs=make(b,d)
    {
        const gs=make(b,d)
        fs[0]=gs[1];gs[1]=fs[1]
        print(fs[0].call(3),tryClose(b),tryClose(d))
    }
    print(fs[0].call(4),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const fs=make(b,d)
    {
        const gs=make(e,f)
        const saved=fs[0]
        fs[0]=gs[1];gs[1]=saved
        print(fs[0].call(3),gs[1].call(4),tryClose(b),tryClose(f))
    }
    print(fs[0].call(5),tryClose(b),tryClose(e),tryClose(f))
}
print(tryClose(d),tryClose(f))
""",
        pairs + """{
    const fs=make(b,d)
    try {
        const gs=make(e,f)
        const alias=fs
        alias[1]=gs[0]
        gs[0]=fs[0]
        print(gs[0].call(3),tryClose(b),tryClose(d),tryClose(e))
        fs[0]=gs[2]
    } catch(err){print(err,fs[1].call(4),tryClose(b),tryClose(e),tryClose(f))}
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        independent + """{
    const fs=make(b,d)
    {
        const [first,second]=fs
        fs[0]=fs[1]
        print(first.call(3),second.call(4),tryClose(b),tryClose(d))
    }
    print(fs[0].call(5),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    {
        const alias=fs
        const [first,second]=alias
        fs[0]=second;alias[1]=first
        print(first.call(3),second.call(4))
    }
    print(fs[0].call(5),fs[1].call(6),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const fs=make(b,d)
    {
        const gs=make(e,f)
        const [first,second]=fs
        fs[0]=gs[1];fs[1]=gs[0]
        print(fs[0].call(3),fs[1].call(4),tryClose(b),tryClose(d))
        fs[0]=first;fs[1]=second
    }
    print(fs[0].call(5),fs[1].call(6),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    for i in 0..2 {
        const [first,second]=fs
        fs[0]=second;fs[1]=first
        print(fs[0].call(3),fs[1].call(4),tryClose(b),tryClose(d))
    }
    print(fs[0].call(5),fs[1].call(6))
}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const fs=make(b,d)
    for i in 0..2 {
        const gs=make(e,f)
        fs[i]=gs[1-i]
        print(fs[i].call(4),tryClose(b),tryClose(d))
    }
    print(fs[0].call(5),fs[1].call(6),tryClose(e),tryClose(f))
}
print(tryClose(e),tryClose(f))
""",
    ]
    cases += [
        independent + """{
    const [first]=make(b,d)
    print(first.call(3),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const [first,second]=make(b,d)
    print(first.call(3),second.call(4),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn bad(b,d){
    const [first,second,third]=make(b,d)
    print("wrong",first.call(3),second.call(4))
}
try {bad(b,d)} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """fn pick(b,d){const fs=make(b,d);const [first]=fs;return first}
{const saved=pick(b,d);print(saved.call(3),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn pick(b,d){const [first]=make(b,d);return first}
{const saved=pick(b,d);print(tryClose(b),tryClose(d),saved.call(3))}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const fs=make(b,d)
    {
        const [first]=make(e,f)
        fs[1]=first
        print(tryClose(d),tryClose(e),tryClose(f))
    }
    print(fs[1].call(4),tryClose(b),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        independent + """try {
    const [first,second,third]=make(b,d)
    print("wrong",first.call(3),second.call(4))
} catch(err){print(err,tryClose(b),tryClose(d))}
""",
    ]
    cases += [
        independent + """{
    const [[a,c]]=[make(b,d)]
    print(a.call(3),c.call(4),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const [[first]]=[make(b,d)]
    print(first.call(3),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn pick(b,d){const [[a,c]]=[make(b,d)];return c}
{const h=pick(b,d);print(h.call(3),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn pick(b,d){const fs=make(b,d);const [[a]]=[fs];fs[0]=fs[1];return a}
{const h=pick(b,d);print(h.call(3),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    {
        const [[[a,c]]]=[[fs]]
        fs[0]=c;fs[1]=a
    }
    print(fs[0].call(3),fs[1].call(4),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """try {
    const [[a,c]]=[make(b,d)]
    print(a.call(3),c.call(4),tryClose(b),tryClose(d))
    throw "exit"
} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """try {
    const [[a,c,f]]=[make(b,d)]
    print("wrong",a.call(3),c.call(4))
} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        pairs + """{
    const fs=make(b,d)
    {
        const [[a,c]]=[make(e,f)]
        fs[1]=a
        print(c.call(4),tryClose(d),tryClose(f))
    }
    print(fs[1].call(5),tryClose(b),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        independent + """{
    const fs=make(b,d)
    {
        const [[a]]=[fs]
        fs[0]=fs[1]
        print(a.call(3),tryClose(b),tryClose(d))
    }
    print(fs[0].call(4),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
    ]
    cases += [
        independent + """{
    const [first,...rest]=make(b,d)
    print(first.call(3),rest[0].call(4),rest.length,tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    const [first,...rest]=fs
    fs[1]=first
    print(fs[1].call(3),rest[0].call(4),tryClose(b),tryClose(d))
    rest[0]=first
    print(rest[0].call(5),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const [first,...rest]=make(b,d)
    const alias=rest
    alias[0]=first
    print(rest[0].call(3),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn pick(b,d){const [first,...rest]=make(b,d);return rest[0]}
{const h=pick(b,d);print(h.call(3),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn pick(b,d){const fs=make(b,d);const [first,...rest]=fs;return rest[0]}
{const h=pick(b,d);print(h.call(3),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const [a,c,f=a]=make(b,d)
    print(a.call(3),c.call(4),f.call(5),f==a,tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn pick(b,d){const fs=make(b,d);const [a,c,f=c]=fs;return f}
{const h=pick(b,d);print(h.call(3),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const [a,...left]=make(b,d)
    const [c,...right]=make(e,f)
    const alias=left
    {
        const saved=alias[0]
        left[0]=right[0];right[0]=saved
    }
    print(alias[0].call(3),right[0].call(4),tryClose(d),tryClose(f))
    alias[0]=a;right[0]=c
    print(tryClose(d),tryClose(f))
}
print(tryClose(b),tryClose(e))
""",
        independent + """try {
    const [first,...rest]=make(b,d)
    print(first.call(3),tryClose(b),tryClose(d))
    print(rest[1].call(4))
} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """{
    const fs=make(b,d)
    {
        const [first,...rest]=fs
        fs[1]=first
        print(rest[0].call(4),tryClose(b),tryClose(d))
    }
    print(fs[1].call(5),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const [a,c=a]=make(b,d)
    print(a.call(3),c.call(4),c==a,tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const [a,c,f=c,...empty]=make(b,d)
    print(a.call(3),f.call(4),f==c,empty.length,tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const [[a,...rest]]=[make(b,d)]
    print(a.call(3),rest[0].call(4),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    const [a,c=fs[9],other=fs[0]]=fs
    fs[0]=c
    print(a.call(3),c.call(4),other.call(5),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """try {
    const fs=make(b,d)
    const [a,c,other=fs[9]]=fs
    print("wrong",a.call(3),c.call(4),other.call(5))
} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """{
    let shift=5
    const [a,c,f=x=>x+shift]=make(b,d)
    shift=9
    print(a.call(3),c.call(4),f.call(5))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const inc=x=>x+7
    const [a,c,f=inc]=make(b,d)
    print(a.call(3),c.call(4),f.call(5))
}
print(tryClose(b),tryClose(d))
""",
        """fn consume(shift){
    const [a,b=x=>x+shift]=[x=>x*2]
    print(a.call(3),b.call(4))
}
consume(7)
""",
    ]
    cases += [
        pairs + """{
    const [[a],[c]]=[make(b,d),make(e,f)]
    print(a.call(3),c.call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(e))
""",
        pairs + """{
    const [[a,...left],[c,...right]]=[make(b,d),make(e,f)]
    print(a.call(3),left[0].call(4),c.call(5),right[0].call(6))
    left[0]=right[0]
    print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(e),tryClose(f))
""",
        pairs + """{
    const fs=make(b,d);const gs=make(e,f)
    {
        const [[a],[c]]=[fs,gs]
        fs[0]=fs[1];gs[0]=gs[1]
        print(a.call(3),c.call(4),tryClose(b),tryClose(e))
    }
    print(fs[0].call(3),gs[0].call(4),tryClose(b),tryClose(e))
}
print(tryClose(d),tryClose(f))
""",
        pairs + """{
    const fs=make(b,d);const alias=fs
    {
        const [[a],[c,h]]=[alias,make(e,f)]
        fs[0]=h
        print(a.call(3),c.call(4),tryClose(b),tryClose(f))
    }
    print(alias[0].call(5),tryClose(b),tryClose(e),tryClose(f))
}
print(tryClose(d),tryClose(f))
""",
        independent + """{
    const fs=make(b,d)
    {
        const [[a],[c,h]]=[fs,fs]
        fs[0]=h
        print(a==c,a.call(3),c.call(4),tryClose(b))
    }
    print(fs[0].call(5),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        pairs + """try {
    const [[a],[c,h,missing]]=[make(b,d),make(e,f)]
    print("wrong",a.call(3),c.call(4),h.call(5))
} catch(err){print(err,tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
""",
        pairs + """fn mark(v){print("second");return v}
try {
    const [[a,c,missing],[h]]=[make(b,d),make(mark(e),f)]
    print("wrong",a.call(3),c.call(4),h.call(5))
} catch(err){print(err,tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
""",
        pairs + """fn pick(b,d,e,f){
    const [[a],[c,h]]=[make(b,d),make(e,f)]
    return h
}
{const saved=pick(b,d,e,f);print(saved.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
print(tryClose(f))
""",
        pairs + """for i in 0..2 {
    const [[a,c],[h,k]]=[make(b,d),make(e,f)]
    print(a.call(i),c.call(i),h.call(i),k.call(i))
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        pairs + """fn pick(b,d,e,f){
    const fs=make(b,d)
    const [[a,...tail],[c]]=[fs,make(e,f)]
    return tail[0]
}
{const saved=pick(b,d,e,f);print(saved.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
print(tryClose(d))
""",
    ]
    cases += [
        independent + """fn index(){print("wrong");return 9}
{
    const fs=make(b,d)
    const [a,c=fs[index()]]=fs
    print(a.call(3),c.call(4),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn index(){print("index");return 2}
try {
    const fs=make(b,d)
    const [a,c,f=fs[index()]]=fs
    print("wrong",f.call(3))
} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """fn index(){print("index");return 1}
fn pick(b,d){
    const fs=make(b,d)
    const [a,c,f=fs[index()]]=fs
    fs[1]=a
    return f
}
{const saved=pick(b,d);print(saved.call(3),tryClose(b),tryClose(d))}
print(tryClose(d))
""",
        independent + """fn pick(b,d,flag){
    const fs=make(b,d)
    const [a,c,f=flag ? a : c]=fs
    fs[1]=a
    return f
}
{const saved=pick(b,d,false);print(saved.call(3),tryClose(b),tryClose(d))}
print(tryClose(d))
""",
        independent + """fn pick(b,d,flag,i,j){
    const fs=make(b,d)
    const [a,c,f=flag ? fs[i] : fs[j]]=fs
    fs[i]=c
    return f
}
{const saved=pick(b,d,true,0,9);print(saved.call(3),tryClose(b),tryClose(d))}
print(tryClose(b))
""",
        independent + """try {
    const fs=make(b,d)
    const i=0;const j=7;const flag=false
    const [a,c,f=flag ? fs[i] : fs[j]]=fs
    print("wrong",f.call(3))
} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """for i in 0..4 {
    const fs=make(b,d)
    const flag=i%2==0
    const [a,c,f=flag ? a : c]=fs
    print(f.call(i+1))
}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const gs=make(e,f)
    {
        const fs=make(b,d);const flag=false
        const [a,c,h=flag ? a : c]=fs
        gs[0]=h
        fs[1]=a
    }
    print(gs[0].call(3),tryClose(b),tryClose(d),tryClose(e))
}
print(tryClose(d),tryClose(f))
""",
    ]
    cases += [
        pairs + """fn pick(b,d,e,f,flag){
    const [[a],[c]]=[make(b,d),make(e,f)]
    return flag?a:c
}
{const h=pick(b,d,e,f,false);print(h.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
print(tryClose(e))
""",
        pairs + """fn pick(b,d,e,f,flag,i,j){
    const fs=make(b,d);const gs=make(e,f)
    return flag?fs[i]:gs[j]
}
{const h=pick(b,d,e,f,true,1,9);print(h.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
print(tryClose(d))
""",
        pairs + """fn index(i){print("index",i);return i}
fn pick(b,d,e,f,flag,i,j){
    const fs=make(b,d);const gs=make(e,f)
    return flag?fs[index(i)]:gs[index(j)]
}
try {const h=pick(b,d,e,f,false,0,2);print("wrong",h.call(3))}
catch(err){print(err,tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
""",
        pairs + """fn trace(label,flag){print(label);return flag}
fn pick(b,d,e,f,x,y){
    const [[a,c],[g,h]]=[make(b,d),make(e,f)]
    return trace("outer",x)?(trace("left",y)?a:c):(trace("right",y)?g:h)
}
{const saved=pick(b,d,e,f,false,false);print(saved.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
print(tryClose(f))
""",
        pairs + """fn pick(b,d,e,f,flag){
    const [[a,c],[g,h]]=[make(b,d),make(e,f)]
    return flag?a:h
}
for i in 0..4 {
    const saved=pick(b,d,e,f,i%2==0)
    print(saved.call(i+1))
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        pairs + """fn left(b,d)=>make(b,d)
fn pick(b,d,e,f,flag){
    const fs=left(b,d);const gs=right(e,f)
    return flag?fs[0]:gs[1]
}
fn right(e,f){const result=make(e,f);return result}
{const h=pick(b,d,e,f,false);print(h.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
print(tryClose(f))
""",
        pairs + """fn fail(v){throw "stop";return v}
try {
    const [[a],[c]]=[make(b,d),make(fail(e),f)]
    print("wrong",a.call(3),c.call(4))
} catch(err){print(err,tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
""",
        pairs + """fn select(flag){print("select",flag);return flag}
fn index(i){print("index",i);return i}
fn pick(b,d,e,f,flag){
    const fs=make(b,d);const gs=make(e,f)
    return select(flag)?fs[index(8)]:gs[index(0)]
}
{const h=pick(b,d,e,f,false);print(h.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
print(tryClose(e))
""",
    ]
    # Reading the array or a saved callback while making the selection
    # must not keep the unselected lease alive after pick returns.
    cases += [independent + "fn pick(b,d){const fs=make(b,d);" + selection + """}
{const t=pick(b,d);print(t.call(3),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""" for selection in [
        "return fs[fs.length-1]",
        "return fs[fs[0].call(1)]",
        "const [a,c]=fs;return fs[a.call(1)]",
        "return fs.length==2?fs[1]:fs[0]",
        "const [a,c,z=fs[fs.length-1]]=fs;return z",
        "const [a,c,z=fs.length==2?a:c]=fs;return z",
        "const [a,c]=fs;return a==c?a:c",
    ]]
    cases += [
        pairs + """{
    const flag=true
    const [a,...tail]=flag?make(b,d):make(e,f)
    print(a.call(3),tail[0].call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const fs=make(b,d);const gs=make(e,f)
    {
        const flag=false
        const [a,...tail]=flag?fs:gs
        gs[0]=fs[0];gs[1]=fs[1]
        print(a.call(3),tail[0].call(4),tryClose(e),tryClose(f))
    }
    print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const fs=make(b,d)
    {
        const flag=false
        const [a,c]=flag?fs:make(e,f)
        fs[0]=c
        print(a.call(3),tryClose(b),tryClose(e))
    }
    print(fs[0].call(4),tryClose(e),tryClose(f))
}
print(tryClose(d),tryClose(f))
""",
        pairs + """fn test(tag,v){print(tag);return v}
{
    const [a,c]=test("if",false)?make(test("wrong",b),d):make(e,test("else",f))
    print(a.call(3),c.call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(e),tryClose(f))
""",
        pairs + """fn choose(label,x){print(label);return x}
{
    const [a]=choose("outer",false)?make(b,d):(choose("inner",true)?make(e,f):make(d,b))
    print(a.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(e))
""",
        pairs + """{
    const x=true;const y=false
    const [[a],[c]]=[x?make(b,d):make(e,f),y?make(b,d):make(e,f)]
    print(a.call(3),c.call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(e))
""",
        pairs + """try {
    const flag=true
    const [a,c,missing]=flag?make(b,d):make(e,f)
    print("wrong",a.call(3),c.call(4))
} catch(err){print(err,tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
""",
        pairs + """for i in 0..4 {
    const [a,...tail]=i%2==0?make(b,d):make(e,f)
    print(a.call(i),tail[0].call(i))
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        pairs + """fn pick(b,d,e,f,flag){
    const [a,...tail]=flag?make(b,d):make(e,f)
    return tail[0]
}
{const saved=pick(b,d,e,f,false);print(saved.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
print(tryClose(f))
""",
        pairs + """fn pick(b,d,e,f,flag){
    const fs=make(b,d);const gs=make(e,f)
    const [a,c]=flag?fs:gs
    fs[0]=gs[1]
    return a
}
{const saved=pick(b,d,e,f,true);print(saved.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
print(tryClose(b))
""",
        pairs + """{
    const fs=make(b,d);const flag=true
    const [a,c,h=c]=flag?fs:make(e,f)
    fs[1]=a
    print(h.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const fs=make(b,d);const flag=false
    const [[a,...tail],[c,h]]=[flag?fs:make(e,f),flag?make(e,f):fs]
    print(a.call(3),tail[0].call(4),c.call(5),h.call(6))
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
    ]
    cases += [
        independent + """fn consume(b,d){
    let a=x=>x;
    [a]=make(b,d)
    print(a.call(3),tryClose(b),tryClose(d))
    return 0
}
consume(b,d)
print(tryClose(b),tryClose(d))
""",
        independent + """fn run(b,d){
    const fs=make(b,d)
    let a=x=>x;
    [a]=fs
    fs[0]=fs[1]
    print(a.call(3),fs[0].call(4),tryClose(b),tryClose(d))
    return 0
}
run(b,d)
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const fs=make(b,d);const gs=make(e,f)
    let a=fs[1];
    [a]=fs
    fs[0]=fs[1]
    print(a.call(3),tryClose(b),tryClose(d));
    [a]=gs
    gs[0]=gs[1]
    print(a.call(4),tryClose(b),tryClose(e))
}
print(tryClose(d),tryClose(e),tryClose(f))
""",
        pairs + """{
    let [a]=make(b,d)
    print(a.call(3),tryClose(b),tryClose(d));
    [a]=make(e,f)
    print(a.call(4),tryClose(b),tryClose(e),tryClose(f))
}
print(tryClose(e))
""",
        pairs + """{
    let [a,c]=make(b,d);
    [a,a]=make(e,f)
    print(a.call(3),c.call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(d),tryClose(f))
""",
        pairs + """{
    let [a]=make(b,d)
    const saved=a;
    [a]=make(e,f)
    print(saved.call(3),a.call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(e))
""",
        pairs + """{
    let [a]=make(b,d)
    for i in 0..3 {
        [a]=make(e,f)
        print(a.call(i+1))
    }
    print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(e))
""",
        independent + """fn pick(b,d){
    const fs=make(b,d)
    let a=fs[1];
    [a]=fs
    fs[0]=fs[1]
    return a
}
{const saved=pick(b,d);print(saved.call(3),tryClose(b),tryClose(d))}
print(tryClose(b))
""",
        independent + """fn run(b,d){
    const fs=make(b,d)
    let a=fs[1];let c=fs[0];let h=fs[0];
    [a,c,h=a]=fs
    print(a.call(3),c.call(4),h.call(5),h==a,h==c,tryClose(b),tryClose(d))
    return 0
}
run(b,d)
print(tryClose(b),tryClose(d))
""",
        independent + """fn run(b,d){
    const fs=make(b,d)
    let a=fs[1];let c=fs[0];
    [a,c=fs[4]]=fs
    print(a.call(3),c.call(4),tryClose(b),tryClose(d))
    return 0
}
run(b,d)
print(tryClose(b),tryClose(d))
""",
        independent + """fn run(b,d){
    const fs=make(b,d)
    let a=fs[1];let c=fs[0];let h=fs[0];
    [a,c,h=fs[1]]=fs
    fs[1]=a
    print(a.call(3),c.call(4),h.call(5),h==c,tryClose(b),tryClose(d))
    return 0
}
run(b,d)
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    let [a,c]=make(b,d)
    let h=c
    try {
        [a,c,h]=make(e,f)
        print("wrong")
    } catch(err){
        print(err,a.call(3),c.call(4),h.call(5),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
    }
}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    let [a]=make(b,d)
    {
        const fs=make(e,f);
        [a]=fs
        fs[0]=fs[1]
        print(a.call(3),tryClose(b),tryClose(e),tryClose(f))
    }
    print(a.call(4),tryClose(d),tryClose(f))
}
print(tryClose(e))
""",
        independent + """fn run(b,d){
    let [a,c]=make(b,d)
    let h=c;
    [a,c,h=a]=[c,a]
    print(a.call(3),c.call(4),h.call(5),h==a,h==c)
    return 0
}
run(b,d)
print(tryClose(b),tryClose(d))
""",
    ]
    cases += [
        pairs + """{
    let [a]=make(b,d)
    let h=a;
    [a,h=a]=[make(e,f)[0]]
    print(a.call(3),h.call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(e))
""",
        pairs + """fn run(b,d,e,f){
    let [a,c]=make(b,d)
    let h=c;
    [a,c,h]=[make(e,f)[0],a,a]
    print(a.call(3),c.call(4),h.call(5),tryClose(b),tryClose(d))
    return 0
}
run(b,d,e,f)
print(tryClose(b),tryClose(e),tryClose(f))
""",
        pairs + """fn pick(b,d,e,f){
    let [a]=make(b,d);
    [a]=make(e,f)
    return a
}
{const saved=pick(b,d,e,f);print(saved.call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
print(tryClose(e))
""",
        pairs + """{
    let [a,...tail]=make(b,d);
    [a,...tail]=make(e,f)
    print(a.call(3),tail[0].call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(e),tryClose(f))
""",
        independent + """{
    let a=x=>x;
    [a]=make(b,d)
    print(a.call(3),tryClose(b))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    let a=x=>x;
    const fs=make(b,d);a=fs[0]
    print(a.call(3),tryClose(b))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    let a=x=>x;
    {const fs=make(b,d);[a]=fs;fs[0]=fs[1]}
    print(a.call(3),tryClose(b))
}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    let [a,c]=make(b,d)
    try {
        [a,c]=[make(e,f)[2],make(e,f)[0]]
        print("wrong")
    } catch(err){
        print(err,a.call(3),c.call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
    }
}
print(tryClose(b),tryClose(d))
""",
        pairs + """{
    const fs=make(b,d);const gs=make(e,f)
    let a=fs[1];
    [a]=fs;
    [a]=gs;
    [a]=fs
    fs[0]=gs[1];gs[0]=gs[1]
    print(a.call(3),fs[0].call(4),tryClose(b),tryClose(e))
}
print(tryClose(b),tryClose(d),tryClose(f))
""",
        # A failed second projection must release the first temporary
        # without overwriting either existing binding.
        pairs + """{
    let [a,c]=make(b,d)
    try {
        [a,c]=[make(e,f)[0],make(e,f)[2]]
        print("wrong")
    } catch(err){
        print(err,a.call(3),c.call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
    }
}
print(tryClose(b),tryClose(d))
""",
    ]
    cases += [
        independent + """fn use(fs,i){return fs[i].call(3)}
{const fs=make(b,d);print(use(fs,1),fs[0].call(2),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn size(fs)=>fs.length
{const fs=make(b,d);print(size(fs),fs[0].call(3),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(fs,i)=>fs[i].call(3)
{
    const fs=make(b,d);const alias=fs
    for i in 0..2 {print(use(alias,i))}
    print(fs[0].call(2),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(fs,i){const h=fs[i];return h.call(3)}
{const fs=make(b,d);print(use(fs,1),fs[0].call(2),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(fs,i)=>relay(i:i,arr:fs)
fn relay(arr,i){const alias=arr;return alias[i].call(5)}
{const fs=make(b,d);print(use(fs,1),fs[0].call(2),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(fs,i){const [a,c]=fs;return a.call(i)+c.call(i)}
{const fs=make(b,d);print(use(fs,1),fs[0].call(2),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(fs,i){const [first,...tail]=fs;return first.call(i)+tail[0].call(i)}
{const fs=make(b,d);print(use(fs,2),fs[0].call(2),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(fs,i){print(fs[i].call(3));throw "stop"}
try {const fs=make(b,d);use(fs,1)} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """fn use(fs,i){print(fs[i].call(3));throw "stop"}
{
    const fs=make(b,d)
    try {use(fs,1)} catch(err){print(err,fs[0].call(2),tryClose(b),tryClose(d))}
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(fs,i){return fs[i].call(3)}
try {const fs=make(b,d);use(fs,2)} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """fn use(xs,ys)=>xs[0].call(3)+ys[1].call(4)
{
    const fs=make(b,d)
    print(use(fs,fs),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(fs,i)=>fs[i].call(3)
{
    const fs=make(b,d)
    print(use(fs,0))
    fs[0]=fs[1]
    print(use(fs,0),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn use(fs,i)=>fs[i].call(3)
fn pick(b,d){
    const fs=make(b,d)
    print(use(fs,1))
    return fs[0]
}
{const h=pick(b,d);print(h.call(2),tryClose(b),tryClose(d))}
print(tryClose(b))
""",
        independent + """fn use(fs,i){return fs[i].call(3)}
print(use(make(b,d),1))
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(fs,i){const [first,second,other=first]=fs;return other.call(i)}
print(use(make(b,d),3))
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(fs,i){print(fs[i].call(3));throw "stop"}
try {use(make(b,d),1)} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """fn use(fs,i){return fs[i].call(3)}
try {use(make(b,d),2)} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """fn use(fs,i)=>fs[i].call(3)
fn fail(){throw "stop";return 0}
try {print(use(make(b,d),fail()))} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        pairs + """fn use(xs,ys)=>xs[0].call(3)+ys[1].call(4)
{
    const fs=make(b,d)
    print(use(fs,make(e,f)))
    print(fs[1].call(3),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(fs,i)=>fs[i].call(3)
fn count(fs)=>fs.length
{const fs=make(b,d);print(use(fs,0))}
print(count(make(b,d)))
print(tryClose(b),tryClose(d))
""",
    ]
    (out / "lambda-reader.jx").write_text("export fn invoke(fs,i)=>fs[i].call(3)\n")
    cases += [
        independent + """import {invoke as callAt} from "./lambda-reader"
{const fs=make(b,d);print(callAt(fs,1),fs[0].call(2),tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """import {invoke as callAt} from "./lambda-reader"
fn relay(i,data)=>callAt(i:i,fs:data)
print(relay(data:make(b,d),i:0))
print(tryClose(b),tryClose(d))
""",
        pairs + """fn mark(label,x){print(label);return x}
fn use(xs,ys)=>xs[0].call(3)+ys[1].call(4)
print(use(ys:make(mark("right",e),f),xs:make(mark("left",b),d)))
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        pairs + """fn fail(){throw "stop";return 0}
fn use(xs,ys,i)=>xs[i].call(3)+ys[i].call(4)
try {print(use(ys:make(e,f),xs:make(b,d),i:fail()))}
catch(err){print(err,tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
""",
        pairs + """fn fail(v){throw "stop";return v}
fn use(xs,ys)=>xs[0].call(3)+ys[1].call(4)
try {print(use(ys:make(e,f),xs:make(b,fail(d))))}
catch(err){print(err,tryClose(b),tryClose(d),tryClose(e),tryClose(f))}
""",
        independent + """fn show(fs,i){print(fs[i].call(3))}
{
    const fs=make(b,d)
    defer show(fs,1)
    print(fs[0].call(2),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn show(fs,i){print(fs[i].call(3))}
{
    defer show(make(b,d),1)
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,d){
    const r=borrowRead(b);const s=borrowRead(d)
    const a=x=>read(r,0)+x
    const c=y=>read(s,0)+y*2
    return [a,c]
}
fn run(b,d,e,f,i){
    let [a,c]=make(b,d)
    let h=c
    try {
        const fs=make(e,f);
        [a,c,h=fs[i]]=fs
    } catch(err){print(err)}
    print(a.call(3),c.call(4),h.call(5),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
    return 0
}
for i in [4,0] {
    const b=buffer(1);const d=buffer(1)
    const e=buffer(1);const f=buffer(1)
    run(b,d,e,f,i)
    print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
""",
        """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,n){const r=borrowRead(b);return (x:i32)=>read(r,0)+x+n}
const b=buffer(1)
{
    let f=(x:i32)=>x
    for i in 0..3 {
        if i==0 {f=make(b,10)}
        if i==2 {f=(x:i32)=>x*2}
        print(f.call(3),tryClose(b))
    }
}
print(tryClose(b))
""",
    ]
    cases += [
        pairs + """fn use(xs,ys){print(xs[0].call(3));return ys[1]}
{
    const fs=make(b,d);const gs=make(e,f)
    const h=use(fs,gs)
    print(h.call(4),tryClose(b),tryClose(f))
}
print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
""",
        pairs + """fn use(xs,ys){print(xs[0].call(3));return ys[1]}
{
    const h=use(make(b,d),make(e,f))
    print(h.call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(f))
""",
        pairs + """fn use(xs,ys){print(xs[0].call(3));return ys}
{
    const gs=make(e,f)
    const alias=use(make(b,d),gs)
    print(alias[1].call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(e),tryClose(f))
""",
        independent + """fn use(xs,ys){print(xs[0].call(3));return ys[1]}
{
    const fs=make(b,d)
    const h=use(xs:fs,ys:fs)
    print(h.call(4),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        pairs + """fn use(xs,ys){print(xs[0].call(3));return ys[1]}
{
    const gs=make(e,f)
    const h=use(ys:gs,xs:make(b,d))
    print(h.call(4),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
print(tryClose(e),tryClose(f))
""",
    ]
    cases += [
        independent + """fn replace(fs){fs[0]=fs[1]}
{
    const fs=make(b,d)
    replace(fs)
    print(fs[0].call(3),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j]}
{
    const fs=make(b,d);const alias=fs
    replace(alias,1,0)
    print(fs[1].call(4),alias[0].call(5),tryClose(b),tryClose(d))
}
print(tryClose(b))
""",
        independent + """fn mark(i){print(i);return i}
fn replace(fs,i,j){fs[i]=fs[j]}
{
    const fs=make(b,d)
    replace(j:mark(1),fs:fs,i:mark(0))
    print(fs[0].call(3),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j]}
{
    const fs=make(b,d)
    {
        const saved=fs[0]
        replace(fs,0,1)
        print(saved.call(3),fs[0].call(4),tryClose(b),tryClose(d))
    }
    print(tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];return fs[i].call(3)}
print(replace(make(b,d),1,0),tryClose(b),tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];throw "stop"}
{
    const fs=make(b,d)
    try {replace(fs,0,1)} catch(err){
        print(err,fs[0].call(4),tryClose(b),tryClose(d))
    }
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j]}
{
    const fs=make(b,d)
    try {replace(fs,0,2)} catch(err){
        print(err,fs[0].call(3),fs[1].call(4),tryClose(b),tryClose(d))
    }
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];return fs[i].call(3)}
try {print("wrong",replace(make(b,d),2,0))} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j]}
{
    const fs=make(b,d)
    replace(fs,0,0)
    print(fs[0].call(3),tryClose(b),tryClose(d))
    replace(fs,0,1)
    replace(fs,1,0)
    print(fs[1].call(4),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];print(fs[i].call(3));throw "stop"}
try {replace(make(b,d),0,1)} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j]}
for i in 0..4 {
    const fs=make(b,d)
    replace(fs,i%2,1-i%2)
    print(fs[0].call(i+1))
}
print(tryClose(b),tryClose(d))
""",
    ]
    cases += [
        independent + """fn replace(fs,i,j){fs[i]=fs[j];return fs[i].call(3)}
try {print("wrong",replace(make(b,d),2,0))} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];print(fs[i].call(3));throw "stop"}
try {replace(make(b,d),0,1)} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];print(fs[i].call(3),tryClose(b),tryClose(d))}
replace(make(b,d),0,1)
print(tryClose(b),tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];return fs[i].call(3)}
fn fail(){throw "stop";return 0}
try {print("wrong",replace(make(b,d),0,fail()))} catch(err){print(err,tryClose(b),tryClose(d))}
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];return fs[i].call(3)}
fn mark(i){print(i);return i}
print(replace(j:mark(1),fs:make(b,d),i:mark(0)),tryClose(b),tryClose(d))
""",
    ]
    cases += [
        independent + """fn replace(fs,i,j){fs[i]=fs[j];return fs[i]}
{
    const saved=replace(make(b,d),0,1)
    print(saved.call(3),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){const saved=fs[i];fs[i]=fs[j];return saved}
{
    const saved=replace(make(b,d),0,1)
    print(saved.call(3),tryClose(b),tryClose(d))
}
print(tryClose(b))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];return fs}
{
    const alias=replace(make(b,d),1,0)
    print(alias[1].call(3),tryClose(b),tryClose(d))
}
print(tryClose(b))
""",
    ]
    cases += [
        independent + """fn replace(fs){fs[0]=fs[1];print(tryClose(b),tryClose(d))}
{
    const fs=make(b,d)
    replace(fs)
    print(fs[0].call(3))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];return fs[i]}
{
    const fs=make(b,d)
    const item=replace(fs,0,1)
    print(item.call(3),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){const saved=fs[i];fs[i]=fs[j];return saved}
{
    const fs=make(b,d)
    {const item=replace(fs,0,1);print(item.call(3),tryClose(b),tryClose(d))}
    print(tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];return fs}
{
    const fs=make(b,d)
    const alias=replace(fs,0,1)
    print(alias[0].call(3),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];print(tryClose(b),tryClose(d))}
{
    const fs=make(b,d)
    {defer replace(fs,0,1);print(tryClose(b),tryClose(d))}
    print(fs[0].call(3))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];print(fs[i].call(3),tryClose(b),tryClose(d))}
{defer replace(make(b,d),0,1);print(tryClose(b),tryClose(d))}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];return fs[i+4]}
{
    const fs=make(b,d)
    try {const item=replace(fs,0,1);print(item.call(3))} catch(e){print(e,tryClose(b),tryClose(d))}
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){if i!=j {fs[i]=fs[j]}}
{
    const fs=make(b,d)
    replace(fs,0,0)
    print(tryClose(b),tryClose(d))
    replace(fs,0,1)
    print(fs[0].call(3),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j]}
{
    const fs=[1,2];replace(fs,0,1);print(fs)
}
{
    const fs=make(b,d)
    replace(fs,0,1)
    print(fs[0].call(3),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j]}
fn relay(a)=>replace(a,0,1)
{
    const fs=make(b,d)
    relay(fs)
    print(fs[0].call(3),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){const old=fs[i];fs[i]=fs[j];print(old.call(3),tryClose(b),tryClose(d))}
{
    const fs=make(b,d)
    replace(fs,0,1)
    print(tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
        independent + """fn replace(fs,i,j){fs[i]=fs[j];print(tryClose(b),tryClose(d));return fs[i]}
{
    const item=replace(make(b,d),0,1)
    print(item.call(3),tryClose(b),tryClose(d))
}
print(tryClose(d))
""",
    ]
    cases += [
        independent + """{
    const fs=make(b,d)
    const g=()=>fs[0].call(1)
    print(g(),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    const g=(i:i32)=>fs[i].call(1)
    print(g(1))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn walk(fs,n){if n==0 {return fs[0].call(1)} return walk(fs,n-1)}
{
    const fs=make(b,d)
    print(walk(fs,3),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn walk(fs,n){if n==0 {return fs[1].call(1)} return walk(fs,n-1)}
print(walk(make(b,d),3),tryClose(b),tryClose(d))
print(tryClose(b),tryClose(d))
""",
        independent + """fn ping(fs,n){if n==0 {return fs[0].call(1)} return pong(fs,n-1)}
fn pong(fs,n){return ping(fs,n)}
{
    const fs=make(b,d)
    print(ping(fs,3))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn walk(fs,gs,n){if n==0 {return fs[0].call(1)} return walk(gs,fs,n-1)}
{
    const fs=make(b,d)
    print(walk(fs,[(x:i32)=>x],1),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn walk(fs,n){if n==0 {return 0} print(fs[0].call(n));return walk(fs,n-1)}
{
    const fs=make(b,d)
    walk(fs,2)
    print(tryClose(b),tryClose(d))
    print(fs[1].call(1))
}
print(tryClose(b),tryClose(d))
""",
        independent + """let keep=(x:i32)=>x
{
    const fs=make(b,d)
    const g=(x:i32)=>fs[0].call(x)
    keep=g
}
print(keep.call(1),tryClose(b),tryClose(d))
""",
        independent + """fn mk(){
    const fs=make(b,d)
    const g=(x:i32)=>fs[1].call(x)
    return g
}
const h=mk()
print(h.call(1),tryClose(b),tryClose(d))
""",
        independent + """let keep=[(x:i32)=>x]
{
    const fs=make(b,d)
    const g=(x:i32)=>fs[0].call(x)
    keep=[g]
}
print(keep[0].call(1),tryClose(b),tryClose(d))
""",
        independent + """let keep=(x:i32)=>x
{
    const fs=make(b,d)
    const g=(x:i32)=>fs[0].call(x)
    const h=(x:i32)=>g(x)+1
    keep=h
}
print(keep.call(1),tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    const g=(x:i32)=>fs[0].call(x)+fs.length
    {
        print(g(1),g(2))
    }
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    const g=(i:i32)=>fs[i].call(1)
    try {print(g(5))} catch(e){print(e,tryClose(b),tryClose(d))}
}
print(tryClose(b),tryClose(d))
""",
    ]
    cases += [
        independent + """fn use(a){return a.call(1)}
{
    const fs=make(b,d)
    print(use(fs[0]),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(a,n){return a.call(n)}
{
    const fs=make(b,d)
    print(use(fs[1],2))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(a){return a.call(1)}
{
    const fs=make(b,d)
    const g=fs[0]
    print(use(g))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn walk(a,c,n){if n==0 {return a.call(1)} return walk(c,a,n-1)}
{
    const fs=make(b,d)
    print(walk(fs[0],fs[1],3),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(a){return a.call(1)}
{
    const fs=make(b,d)
    try {print(use(fs[4]))} catch(e){print(e,tryClose(b),tryClose(d))}
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(a){return a.call(1)}
fn idx(){print("i");return 1}
{
    const fs=make(b,d)
    print(use(fs[idx()]),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(a){return a.call(1)}
{
    const fs=make(b,d)
    print(use(a:fs[1]),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
    ]
    cases += [
        independent + """{
    const fs=make(b,d)
    for f in fs {print(f.call(1))}
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn total(xs){let t=0;for f in xs {t+=f.call(1)};return t}
{
    const fs=make(b,d)
    print(total(fs))
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    for f, i in fs {print(i,f.call(i))}
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    let s=0
    for f in fs {if s>100 {break}
 s+=f.call(1)}
    print(s)
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    for f, i in fs {if i==1 {print(f.call(2),tryClose(b),tryClose(d))}}
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(f){return f.call(1)}
{
    const fs=make(b,d)
    for f in fs {print(use(f))}
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """{
    const fs=make(b,d)
    try {for f in fs {print(f.call(1));throw "x"}} catch(e){print(e,tryClose(b),tryClose(d))}
}
print(tryClose(b),tryClose(d))
""",
    ]
    cases += [
        independent + """class Runner(n:i32) {run(f)=>f.call(n)}
{
    const fs=make(b,d)
    const r=Runner(3)
    print(r.run(fs[0]))
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """class R(n:i32) {run(f)=>f.call(n)}
{
    const fs=make(b,d)
    const r=R(2)
    for f in fs {print(r.run(f))}
    const g=fs[1]
    print(r.run(g),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """class R(n:i32) {run(xs)=>xs[0].call(n)}
{
    const fs=make(b,d)
    const r=R(2)
    print(r.run(fs),tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
    ]
    worker_cases(seed, out, host, stages[-1], "lambda", "", [(body, "") for body in cases],
                 production=True)
    # The production backend rejects spread callback arrays, so these
    # self-hosted cleanups are checked against the seed VM alone.
    spread = [
        independent + """fn two(a,c){print(a.call(1),c.call(2))}
{
    const fs=make(b,d)
    two(...fs)
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(xs){print(xs[0].call(3))}
{
    const fs=make(b,d)
    use(...[fs])
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """let keep=[(x:i32)=>x]
fn use(xs){keep=xs;return 0}
{
    const fs=make(b,d)
    use(...[fs])
}
print(keep[1].call(1),tryClose(b),tryClose(d))
""",
        independent + """fn two(a,c){print(a.call(1),c.call(2))}
{
    const fs=make(b,d)
    try {two(...fs,...fs)} catch(e){print("arity",tryClose(b),tryClose(d))}
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn three(x,a,c){print(x,a.call(1),c.call(2))}
{
    const fs=make(b,d)
    three(7,...fs)
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
    ]
    # Rest parameters take the same route: the production backend cannot
    # infer these untyped callbacks through a rest array.
    spread += [
        independent + """fn all(...gs){print(gs[0].call(1),gs.length)}
{
    const fs=make(b,d)
    all(...fs)
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn all(...gs){let t=0;for g in gs {t+=g.call(1)};return t}
{
    const fs=make(b,d)
    print(all(fs[0],fs[1]))
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn all(n,...gs){return gs[0].call(n)+gs.length}
{
    const fs=make(b,d)
    print(all(2,fs[1]))
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn all(n,...gs){return gs[0].call(n)}
{
    const fs=make(b,d)
    const g=fs[0]
    print(all(3,g,fs[1]))
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn all(...gs){return gs.length}
{
    const fs=make(b,d)
    print(all())
    print(tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """let keep=[(x:i32)=>x]
fn all(...gs){keep=gs;return 0}
{
    const fs=make(b,d)
    all(fs[0],fs[1])
}
print(keep[1].call(1),tryClose(b),tryClose(d))
""",
    ]
    # Temporary factory results lent through a spread to a reading callee.
    spread += [
        independent + """fn two(a,c){print(a.call(1),c.call(2))}
two(...make(b,d))
print(tryClose(b),tryClose(d))
""",
        independent + """fn use(xs){print(xs[1].call(3))}
use(...[make(b,d)])
print(tryClose(b),tryClose(d))
""",
        independent + """fn all(...gs){print(gs[1].call(1))}
all(...make(b,d))
print(tryClose(b),tryClose(d))
""",
        independent + """fn two(a,c){print(a.call(1),c.call(2));throw "stop"}
try {two(...make(b,d))} catch(e){print(e,tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn two(a,c){return a.call(1)+c.call(2)}
{
    const n=two(...make(b,d))
    print(n,tryClose(b),tryClose(d))
}
print(tryClose(b),tryClose(d))
""",
        independent + """fn two(a,c){print(a.call(1),c.call(2))}
fn fail(){throw "x";return [(x:i32)=>x]}
try {two(...make(b,d),...fail())} catch(e){print(e,tryClose(b),tryClose(d))}
print(tryClose(b),tryClose(d))
""",
        independent + """fn two(a,c){return a.call(1)+c.call(2)}
const fs=[1]
print(7,two(...make(b,d)),tryClose(b),tryClose(d))
""",
    ]
    worker_cases(seed, out, host, stages[-1], "lambda-spread", "", [(body, "") for body in spread])
    print("Lambda syntax, captures, higher-order calls and cleanup verified")


def forwarded_handles(seed, out, host, stages):
    imports = """import {buffer,borrowRead as share,borrowWrite as lock,write,read,release,close,state,tryClose} from "std.resource"
import {slot,submit,pending,status,shutdown} from "std.task"
"""
    (out / "relay-origin.jx").write_text(imports + "export fn pick(b)=>[share(b)]\n")
    (out / "relay-middle.jx").write_text("""import {pick as make} from "./relay-origin"
export fn relay(b){const x=make(b);const y=x;return y}
""")
    sources = [
        "fn make(b)=>[share(b)]\nfn relay(b)=>make(b)",
        "fn relay(b)=>wrap(b)\nfn wrap(b)=>make(b)\nfn make(b)=>[share(b)]",
        "fn relay(b){return make(b)}\nfn make(b)=>[share(b)]",
        "fn make(b)=>[share(b)]\nfn relay(b){const v=make(b);return v}",
        "fn make(b)=>[share(b)]\nfn relay(b){const x=make(b);const y=x;const z=y;return z}",
        'import {relay} from "./relay-middle"',
        'import {pick as acquire} from "./relay-origin"\nfn relay(b)=>acquire(b)',
        "fn make(b)=>[share(b)]\nfn relay(b){if true{return make(b)};return make(b)}",
        "fn make(b)=>[share(b)]\nfn relay(b)=>true?make(b):make(b)",
    ]
    cases = [source + """
const b=buffer(1)
{const v=relay(b);print(read(v[0],0),tryClose(b))}
print(tryClose(b))
""" for source in sources]
    cases += [
        """fn make(b)=>lock(b)
fn relay(b)=>make(b)
const b=buffer(1)
print(write(relay(b),0,27),read(share(b),0),tryClose(b))
""",
        """fn make(b)=>[[share(b)]]
fn relay(b){const x=make(b);const y=x;return y}
const b=buffer(1)
try {const a=relay(b);print(close(b),read(a[0][0],0));throw "stop"} catch(e){print(e,state(b))}
""",
        """fn make()=>[slot()]
fn relay()=>make()
fn send(b){const a=relay();return submit(a[0],b)}
print(status(send(buffer(1))))
""",
        """fn make(b)=>[lock(b)]
fn relay(b)=>make(b)
const b=buffer(1)
for i in 0..6 {const v=relay(b);if i==1 {continue};write(v[0],0,i)}
print(read(share(b),0),tryClose(b))
""",
        """fn make(b)=>[share(b)]
fn relay(b)=>make(b)
const b=buffer(1)
print(relay(b).length,tryClose(b))
""",
        """fn make(b)=>[share(b)]
fn relay(b)=>make(b)
const b=buffer(1)
let saved=share(buffer(1))
{const x=relay(b);saved=x[0]}
print(tryClose(b),read(saved,0),release(saved),tryClose(b))
""",
        """fn make(b)=>[share(b)]
fn relay(b,p,c){if c{return make(b)};return p}
const b=buffer(1);const r=share(b)
{const a=relay(b,[r],false);print(read(a[0],0))}
print(tryClose(b),read(r,0),release(r),tryClose(b))
""",
        """let saved=share(buffer(1))
fn make(b)=>[share(b)]
fn save(x){saved=x[0];return 1}
fn relay(b){const x=make(b);const y=x;save(x);return y}
const b=buffer(1)
{const a=relay(b);print(read(a[0],0))}
print(tryClose(b),read(saved,0),release(saved),tryClose(b))
""",
        """fn make(b)=>[share(b)]
fn relay(b)=>[make(b)]
const b=buffer(1)
{const a=relay(b);print(tryClose(b),read(a[0][0],0),release(a[0][0]))}
print(tryClose(b))
""",
        """fn make(b)=>[share(b)]
fn relay(b)=>make(b)[0]
const b=buffer(1)
{const r=relay(b);print(tryClose(b),read(r,0),release(r))}
print(tryClose(b))
""",
        """fn ping(b)=>pong(b)
fn pong(b)=>ping(b)
fn make(b)=>[share(b)]
fn relay(b)=>make(b)
const b=buffer(1)
{const a=relay(b);print(read(a[0],0))}
print(tryClose(b))
""",
        """interface Step {call(i:i32):i32}
fn make(b):Step {let r=share(b);return fn Step(i)=>read(r,i)}
fn relay(b):Step {const f=make(b);return f}
const b=buffer(1)
{const f=relay(b);print(f(0),tryClose(b))}
print(tryClose(b))
""",
        """interface Step {call(i:i32):i32}
fn make(b):Step {const r=share(b);return fn Step(i)=>read(r,i)}
fn relay(b):Step=>make(b)
fn wrap(b):Step {const f=relay(b);return fn Step(i)=>f(i)+1}
const b=buffer(1);const g=wrap(b)
print(tryClose(b),g(0))
""",
    ]
    worker_cases(seed, out, host, stages[-1], "relay", imports, [(body, "") for body in cases], production=True)
    print("Forwarded factory values, aliases and escaping callers verified")


def worker_cases(seed, out, host, compiler, prefix, imports, cases, *, production=False):
    for i, (body, reason) in enumerate(cases):
        name = f"{prefix}-case-{i}"
        path = name + ".jx"
        (out / path).write_text(imports + body)
        status = int(bool(reason))
        expected, error = run(out, [seed, "run", path], status)
        require(reason.encode() in error and b"wrong" not in expected, f"{name}: {error!r}")
        if prefix == "scan" and i == 0:
            require(expected == b"".join(f"{n}\n".encode() for n in range(24)), "scan race")
        obj = out / (name + ".jxb")
        run(out, [compiler, path, obj])
        exe, = native_build(out, host, [compiler], path, name)
        commands = [[host, "run", obj], [exe]]
        if production:
            app = out / f"{name}-production"
            run(out, [seed, "build", path, "-o", app])
            commands.append([app])
        for cmd in commands:
            stdout, stderr = run(out, cmd, status)
            require(expected == stdout and reason.encode() in stderr,
                    f"{cmd}: {stdout!r} {stderr!r}")


def scan_workers(seed, out, host, stages):
    imports = """import {buffer,borrowWrite,borrowRead,write,read,close} from "std.resource"
import {slot,submit,status,pending,shutdown,startScan,join,joined,joinFor,requestStop,resultBuffer} from "std.task"
const q=slot()
"""
    # Never require one particular winner of the stop/commit race.
    cases = [
        ("""parallel all {
    for i in 0..24 {
        const b=buffer(513)
        write(borrowWrite(b),0,i)
        submit(q,b)
        const w=startScan(q)
        const alias=w
        const stop=requestStop(w)
        const poll=joinFor(alias,0)
        if joined(w)!=(poll!="timeout") {print("bad poll")}
        const end=joinFor(w,5000)
        if end!=(stop?"cancelled":"completed") {print("bad outcome")}
        if join(w)!=end {print("unstable")}
        if requestStop(alias) {print("late stop")}
        if !stop {print(read(borrowRead(resultBuffer(w)),512)==i?i:i+1)}
        else {print(i)}
    }
}
""", ""),
        ("""fn show(items){print(joined(items[0]),joined(items[1]));return 0}
parallel all {
    submit(q,buffer(0))
    const first=startScan(q)
    const jobs=[first,first]
    for i in 0..4 {
        defer show(jobs)
        parallel all {
            submit(q,buffer(0))
            jobs[1]=startScan(q)
            defer show(jobs)
            if i==0 {continue}
            break
        }
    }
    print(join(first))
}
""", ""),
        ("""parallel all {
    const b=buffer(3)
    write(borrowWrite(b),0,-7)
    write(borrowWrite(b),2,3)
    const t=submit(q,b)
    const w=startScan(q)
    print(w,String(w),status(t),pending(q),shutdown(q))
    const r=resultBuffer(w)
    print(read(borrowRead(r),2),close(r),join(w))
    resultBuffer(w)
}
""", "worker result already taken"),
        ("""fn bad(){
    const b=buffer(2)
    write(borrowWrite(b),0,2147483647)
    write(borrowWrite(b),1,1)
    submit(q,b)
    return startScan(q)
}
errdefer print("outer")
parallel all {
    bad()
    submit(q,buffer(0))
    startScan(q)
    bad()
    defer print("inner")
}
""", "parallel all: #1: worker i32 overflow; #3: worker i32 overflow"),
        ("""fn report(t){print(status(t),pending(q));return 0}
parallel all {
    submit(q,buffer(0))
    const first=startScan(q)
    for i in 0..15 {submit(q,buffer(0));startScan(q)}
    print(join(first))
    parallel all {
        submit(q,buffer(0))
        startScan(q)
        const t=submit(q,buffer(1))
        errdefer report(t)
        startScan(q)
    }
}
""", "worker limit exceeded (16 unjoined workers)"),
        ("startScan(q)", "startScan requires a parallel all block"),
        ("parallel all {startScan(q)}", "task slot is empty"),
        ("shutdown(q);parallel all {startScan(q)}", "task slot is disconnected"),
        ("parallel all {submit(q,buffer(0));joinFor(startScan(q),-1)}",
         "timeout must be non-negative"),
    ]
    worker_cases(seed, out, host, stages[-1], "scan", imports, cases)
    print("Background scan, timed join, cancellation and group cleanup verified")


def map_workers(seed, out, host, stages):
    imports = """import {slot,submit,status,pending,startMap as go,join,joined,joinFor,
resultBuffer,setDeadline,cancelGroup} from "std.task"
import {buffer,borrowRead,read,borrowWrite,write,release} from "std.resource"
const q=slot()
"""
    (out / "map-lib.jx").write_text("""fn hidden(x:i32):i32=>x*3
export fn transform(x:i32):i32=>hidden(x)+1
""")
    cases = [
        ("""import {transform as adjust} from "./map-lib"
fn hidden(x:i32):i32=>x+100
fn f(x:i32):i32 {
    const y=adjust(x)
    const neg:bool=x<0
    if neg {const y=-x;return y<8?y:adjust(y)}
    {const x=adjust(y); if x>10 {return (x&255)^3}}
    return x==0 ? 17 : 100%x
}
const b=buffer(513)
const w=borrowWrite(b)
for i in 0..513 {write(w,i,i-256)}
release(w)
submit(q,b)
parallel {
    const r=borrowRead(resultBuffer(go(q,f)))
    for i in 0..513 {if read(r,i)!=f(i-256) {print("wrong",i)}}
    print(read(r,0),read(r,256),read(r,512))
}
""", ""),
        ("""parallel {
    print(setDeadline(120000),setDeadline(180000))
    parallel all {
        print(setDeadline(200000),setDeadline(60000))
        parallel {print(setDeadline(90000),setDeadline(30000))}
    }
    print(setDeadline(90000))
}
""", ""),
        ("""fn f(x:i32):i32=>1%x
parallel {
    submit(q,buffer(0))
    print(join(go(q,f)))
    submit(q,buffer(1))
    go(q,f)
    defer print("inside")
}
""", "parallel: #2: worker remainder by zero"),
        ("""fn zero(x:i32):i32{const unused=1%x;return x}
fn ignore(x:i32):i32=>1
fn over(x:i32):i32=>ignore(2147483647+(x+1))
parallel all {
    submit(q,buffer(1));go(q,zero)
    submit(q,buffer(1));go(q,over)
}
""", "parallel all: #1: worker remainder by zero; #2: worker i32 overflow"),
        ("""fn f(x:i32):i32=>x+19
parallel {
    submit(q,buffer(1))
    const w=go(q,f)
    print(join(w),cancelGroup(),cancelGroup())
    print(joinFor(w,0),read(borrowRead(resultBuffer(w)),0))
}
""", "task group cancelled"),
        ("""fn f(x:i32):i32=>x+1
fn report(t){print(pending(q),status(t));return 0}
const t=submit(q,buffer(1))
errdefer report(t)
parallel all {
    print(setDeadline(0),cancelGroup(),setDeadline(3000))
    parallel {go(q,f)}
}
""", "task group deadline exceeded"),
        # The second large allocation must be able to grow the native
        # arena in place while the first worker still owns its mapping.
        ("""fn inc(x:i32):i32=>x+1
parallel all {
    submit(q,buffer(1048576))
    const a=go(q,inc)
    submit(q,buffer(1048576))
    const b=go(q,inc)
    print(read(borrowRead(resultBuffer(a)),1048575),read(borrowRead(resultBuffer(b)),1048575))
}
""", ""),
        ("parallel {setDeadline(-1)}", "timeout must be non-negative"),
        ("cancelGroup()", "task group operation requires"),
    ]
    worker_cases(seed, out, host, stages[-1], "map", imports, cases)
    # These programs must fail before publishing either artifact.
    for i, decl in enumerate([
        "const k=7;fn f(x:i32):i32=>x+k",
        "fn f(x:i32):i32=>f(x)",
        "fn f(x:i32):i32{print(x);return x}",
        "fn f(x:i32=2):i32=>x",
        "fn f(x:i32):i32{const v:bool=x;return x}",
        "fn f(x:i32):i32{if x>0 {const x=x+1;return x}return x}",
        "fn f(x:i32):i32=>x" + "+1"*32,
    ]):
        (out / "bad-map.jx").write_text(imports + decl + "\nparallel {go(q,f)}")
        for suffix, flags in (("jxb", []), ("jxe", ["--native"])):
            dest = out / f"bad-map-{i}.{suffix}"
            stdout, stderr = run(out, [stages[-1], "bad-map.jx", dest, *flags], 1)
            require(not stdout and b"startMap requires a named" in stderr and not dest.exists(),
                    f"invalid map {i}: {stderr!r}")
    print("Closed map kernels, fast failure, deadlines and group cancellation verified")


def plan_workers(seed, out, host, stages):
    imports = """import {buffer,borrowRead,borrowWrite,write,read,release,close,tryClose,state} from "std.resource"
import {slot,submit,status,planScan,planMap,planReadScan,planRangeScan,planWriteMap,
after,afterBoth,afterEither,runPlan,join,joinFor,joined,resultBuffer,requestStop} from "std.task"
fn make(q){submit(q,buffer(1));return planScan(q)}
fn inc(x:i32):i32=>x+1
const q=slot()
"""
    # Check the exact rule sites on a blocked choice. On error the draft
    # must be stopped before the first errdefer can implicitly release it.
    cycle = """fn observe(w){print(joined(w),join(w));return 0}
parallel {
    const a=make(q);const b=make(q);const c=make(q)
    errdefer observe(c)
    afterEither(a,b,c)
    after(b,a)
    after(c,b)
}
"""
    cases = [
        (cycle, "task dependency deadlock: #3 at plan-case-0.jx:13:5 -> #2 at "
                "plan-case-0.jx:12:5 -> #1 at plan-case-0.jx:11:5 -> #3"),
        ("""parallel all {
    const a=make(q);const b=make(q)
    print(afterEither(a,a,b),joinFor(a,60000),runPlan(),joined(b))
    const c=make(q);const d=make(q)
    print(join(a),join(b),after(c,d),runPlan(),runPlan(),join(c),join(d))
    const e=make(q);const f=make(q)
    print(requestStop(e),join(e),runPlan(),join(f))
}
""", ""),
        ("""parallel all {
    submit(q,buffer(12289))
    const w=planMap(q,inc)
    submit(q,resultBuffer(w))
    const r=borrowRead(resultBuffer(planScan(q)))
    print(read(r,0),read(r,4095),read(r,4096),read(r,8192),read(r,12288))
}
""", ""),
        ("""parallel all {
    const a=make(q);const b=make(q)
    after(a,b);afterBoth(b,b,a)
}
""", "task dependency deadlock"),
        ("parallel {const a=make(q);parallel {after(make(q),a)}}",
         "dependencies require workers in the same open plan"),
        ("parallel {const a=make(q);runPlan();after(make(q),a)}",
         "dependencies require workers in the same open plan"),
        ("parallel {const a=make(q);const b=make(q);after(a,b);after(a,b)}",
         "worker already has a dependency rule"),
        ("""const b=buffer(4)
parallel all {
    const a=planReadScan(b);const c=planReadScan(b)
    print(join(a),tryClose(b),close(b),state(b),join(c),state(b))
}
""", ""),
        ("""const b=buffer(524289)
parallel all {
    const gate=planRangeScan(b,524288,524289)
    for i in 0..8 {
        const w=planWriteMap(b,i*65536,(i+1)*65536,inc)
        after(w,gate)
    }
    print(runPlan(),join(gate),status(submit(q,b)))
}
const r=borrowRead(b)
for i in 0..8 {print(read(r,i*65536),read(r,i*65536+65535))}
print(read(r,524288))
""", ""),
        ("""parallel all {
    for i in 0..64 {
        const a=make(q);const b=make(q);const c=make(q)
        afterEither(a,b,c);after(b,a)
        if i%2==0 {requestStop(c)}
        if joinFor(b,0)=="timeout" {join(b)}
        join(a);join(c)
    }
}
print("ok")
""", ""),
    ]
    setup = """fn fail(x:i32):i32=>10%(4-x)
fn inspect(b){const r=borrowRead(b);print(read(r,0),read(r,1),read(r,2),read(r,3));return 0}
const b=buffer(4)
for i in 0..4 {write(borrowWrite(b),i,i+1)}
const alias=[b]
errdefer inspect(b)
parallel all {
"""
    for body, reason in [
        ("planWriteMap(b,0,2,inc);planWriteMap(b,2,4,fail)", "worker remainder by zero"),
        ("planWriteMap(b,0,3,inc);planWriteMap(alias[0],2,4,inc)", "overlapping buffer write ranges"),
        ("planRangeScan(b,1,4);planWriteMap(alias[0],2,4,inc)", "buffer borrow conflict"),
        ("planWriteMap(b,1,3,inc);parallel {planRangeScan(b,2,4)}", "buffer borrow conflict"),
        ("planRangeScan(b,3,2)", "buffer read range out of bounds"),
        ("planWriteMap(b,0,5,inc)", "buffer write range out of bounds"),
        ("resultBuffer(planWriteMap(b,1,3,inc))", "planWriteMap writes back to its input"),
        ("const a=planWriteMap(b,0,2,inc);const c=planRangeScan(b,2,4);join(a);"
         "planWriteMap(b,0,2,inc)", "overlapping buffer write ranges"),
    ]:
        cases.append((setup + body + "\n}", reason))
    worker_cases(seed, out, host, stages[-1], "plan", imports, cases)
    print("Plan batches, dependency diagnostics, shared reads and range writeback verified")


def pattern_order(seed, out, host, stages):
    path = "pattern-options.jx"
    (out / path).write_text('''fn mark(n) {print("fallback", n);return n}
fn show({data:[a=mark(3),b=a+2,...tail]=[],old:x=7,...rest},copy=b) {
    print(a,copy,x,JSON.stringify(tail),JSON.stringify(rest))
}
show(JSON.parse('{"keep":null,"old":false,"data":[null,0,8],"z":0}'))
show({t:true})
let x=9
let y=8
let rest={}
({x=1,y=x,...rest}={k:0})
print(x,y,JSON.stringify(rest))
''')
    expected = b'''null 0 false [8] {"keep":null,"z":0}
fallback 3
3 5 7 [] {"t":true}
1 9 {"k":0}
'''
    obj = out / "pattern-options.jxb"
    run(out, [stages[0], path, obj])
    run(out, [seed, "build", path, "-o", "pattern-production"])
    commands = [[seed, "run", path], [out / "pattern-production"], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "pattern-options"))
    for cmd in commands:
        require(run(out, cmd) == (expected, b""), f"lazy defaults and rest: {cmd}")

    # Explicit arguments run before a failed pattern read. A skipped
    # default must not run until the pattern has succeeded.
    path = "pattern-order.jx"
    (out / path).write_text(
        "fn trace(n:i32):i32 {print(n);return n}\n"
        "fn f([a,b]:i32[], x:i32=trace(3), y:i32=trace(4))=>b\n"
        "print(f([trace(1)], y:trace(2)))\n")
    obj = out / "pattern-order.jxb"
    run(out, [stages[0], path, obj])
    commands = [[seed, "run", path], [host, "run", obj]]
    commands.extend([exe] for exe in native_build(out, host, stages, path, "pattern-order"))
    for cmd in commands:
        stdout, stderr = run(out, cmd, 1)
        require(stdout == b"1\n2\n" and b"index out of bounds" in stderr,
                f"parameter evaluation order: {stdout!r} {stderr!r}")
    print("Explicit argument and default evaluation order verified")


def class_scope_failures(seed, out, host, stages):
    cases = [
        ("member", "class C(n) { f(){return n;let n=3} }\nC(1).f()", "n"),
        ("later-param", "class C(n) { f(a=n,n=2)=>a }\nC(1).f(n:9)", "n"),
        ("later-field", "class C(x=y,y=2)\nprint(C{y:4,x:3}); C(y:9)", "y"),
        ("later-call", "class C(x)\nfn f(a=C(2),C=1)=>a\nf(C:8)", "C"),
        ("loop-init", "class C(x) {f(){for(let x=x;false;) {}}}\nC(1).f()", "x"),
        ("early-write", "fn log(){print(7);return 1}\n{x=log();let x=2}", "x"),
        ("early-update", "fn log(){print(7);return 1}\n{x+=log();let x=2}", "x"),
        ("missing-var", "class C(x=this)\nprint(C{x:1});C()", "unknown variable 'this'"),
        ("missing-fn", "class C(x=f()) {f()=>1}\nprint(C{x:1});C()", "unknown function 'f'"),
    ]
    for name, source, reason in cases:
        stem = f"scope-{name}"
        path = f"{stem}.jx"
        (out / path).write_text(source)
        message = (reason if name.startswith("missing-") else
                   f"cannot access '{reason}' before initialization").encode()
        expected, diagnostic = run(out, [seed, "run", path], 1)
        require(message in diagnostic, f"{name}: seed {diagnostic!r}")
        obj = out / f"{stem}.jxb"
        run(out, [stages[0], path, obj])
        commands = [[host, "run", obj]]
        commands.extend([exe] for exe in native_build(out, host, stages, path, stem))
        for cmd in commands:
            stdout, stderr = run(out, cmd, 1)
            require(stdout == expected and message in stderr, f"{name}: {stdout!r} {stderr!r}")
    print(f"{len(cases)} class and local initialization failures verified")


def method_failures(seed, out, host, stages):
    # Bad labels and arity are diagnosed only after every explicit
    # argument has run, and before any defaults inside the method.
    setup = """fn trace(n:i32) {print(n);return n}
class C {
    f(a,b=trace(9))=>a
    parts([x],b=trace(9))=>x
}
class Other { f(z)=>z }
struct Record { x:i32 }
fn choose() {trace(0);return C()}
"""
    cases = [
        ("label", "choose().f(z:trace(1))", b"unknown argument 'z'"),
        ("required", "choose().f(b:trace(1))", b"missing required argument 'a'"),
        ("pattern", "choose().parts(b:trace(1))", b"missing required positional argument 1"),
        ("hidden", "choose().parts(x:trace(1))", b"unknown argument 'x'"),
        ("duplicate", "choose().f(trace(1),a:trace(2))", b"duplicate argument 'a'"),
        ("excess", "choose().f(trace(1),trace(2),trace(3),b:trace(4))", b"too many positional arguments"),
        ("missing", "choose().absent(x:trace(1))", b"unknown method 'absent'"),
        ("array", "[1].push(x:trace(1))", b"method 'push' does not accept named arguments"),
        ("text", "'hi'.slice(start:trace(1),end:trace(2))", b"method 'slice' does not accept named arguments"),
        ("record", "Record{x:1}.f(a:trace(1))", b"method 'f' does not accept named arguments"),
    ]
    for name, call, message in cases:
        stem = f"method-error-{name}"
        path = f"{stem}.jx"
        (out / path).write_text(setup + call + "\n")
        expected, diagnostic = run(out, [seed, "run", path], 1)
        require(message in diagnostic and b"9\n" not in expected, f"{name}: seed {diagnostic!r}")
        obj = out / f"{stem}.jxb"
        run(out, [stages[0], path, obj])
        commands = [[host, "run", obj]]
        commands.extend([exe] for exe in native_build(out, host, stages, path, stem))
        for cmd in commands:
            stdout, stderr = run(out, cmd, 1)
            require(stdout == expected and message in stderr, f"{name}: {stdout!r} {stderr!r}")
    print(f"{len(cases)} named method diagnostics and side effects verified")


def cleanup_failures(seed, out, host, stages):
    nested = """import {clean as finish} from "./cleanup-lib"
fn work(n:i32):i32 {
    defer print("first")
    errdefer print("rollback")
    defer finish(0)
    defer finish(1)
    return n+1
}
errdefer print("outer")
"""
    cases = [
        ("capture", """fn mark(i:i32):i32 {print(i);return i}
defer print("A")
if false {defer print(mark(8))}
errdefer print("B")
{defer print("C");errdefer print(mark(1),1%mark(0),mark(2))}
defer print("never")
""", b"remainder by zero"),
        ("nested", nested + "print(work(1))", b"remainder by zero"),
        ("primary", nested + "print(work(2147483647))", b"overflow"),
        ("skip", """fn bad(){print(1%0)}
defer print("A");errdefer print("B");defer bad();errdefer print("skipped")""", b"remainder by zero"),
        ("parse", """errdefer print("parse");print(JSON.parse("{"))""", b"JSON.parse"),
        ("depth", "fn f(){defer f()}\nerrdefer print(1);defer f()", b"cleanup depth exceeded"),
        ("cast", "fn f():i32 {defer print(1);errdefer print(2);return false}\nf()", b""),
    ]

    def commands(stem, source):
        path = f"{stem}.jx"
        (out / path).write_text(source)
        obj = out / f"{stem}.jxb"
        run(out, [stages[0], path, obj])
        return [[seed, "run", path], [host, "run", obj],
                *([exe] for exe in native_build(out, host, stages, path, stem))]

    for name, source, message in cases:
        reference, *products = commands("cleanup-" + name, source)
        expected, error = run(out, reference, 1)
        require(message in error and expected, f"{name}: seed {error!r}")
        for cmd in products:
            stdout, stderr = run(out, cmd, 1)
            require(stdout == expected and message in stderr and len(stderr.splitlines()) == 1,
                    f"{name}: {stdout!r} {stderr!r}")
    for cmd in commands("cleanup-exit", 'import {setExitCode as stop} from "std.process"\ndefer stop(27)'):
        require(run(out, cmd, 27) == (b"", b""), "deferred standard function")
    # Verify a failing print still runs the previously registered action.
    source = r"""import {writeStderr} from "std.io"
fn note() {const _,_=writeStderr("unwound\n")}
errdefer note()
defer print(1)
"""
    with open("/dev/full", "wb") as full:
        for cmd in commands("cleanup-full", source):
            p = subprocess.run(cmd, cwd=out, env={}, stdout=full, stderr=subprocess.PIPE, timeout=10)
            require(p.returncode == 1 and p.stderr.count(b"unwound\n") == 1
                    and len(p.stderr.splitlines()) == 2, f"cleanup stdout: {p.stderr!r}")
    print("Cleanup failure order, first error, depth, exit code and failed output verified")


def native_failures(out, host, stages):
    for name, source, error in [
        ("emptyquote", 'import {quoteChar} from "std.unicode"\nprint(quoteChar(""))',
         b"expected a single Unicode scalar"),
        ("longquote", 'import {quoteChar} from "std.unicode"\nprint(quoteChar("a甲"))',
         b"expected a single Unicode scalar"),
        ("badexit", 'import {setExitCode} from "std.process"\nsetExitCode(256)',
         b"exit code must be in 0..255"),
        ("field", "class A(x)\nclass B(y)\nprint(B(1).x)", b"property 'x' not found"),
        ("fixedfield", "class A(x)\nconst obj={}\nA(1).newKey=1", b"property 'newKey' not found"),
        ("has-key", "print(JSON.has({},1))", b"JSON.has expects an object"),
        ("has-target", 'print(JSON.has([],"x"))', b"JSON.has expects an object"),
        ("ascii-low", 'import {fromCode} from "std.ascii"\nprint(fromCode(-1))',
         b"ASCII code must be in 0..127"),
        ("ascii-high", 'import {fromCode} from "std.ascii"\nprint(fromCode(128))',
         b"ASCII code must be in 0..127"),
        ("ascii-case", 'import {toLower} from "std.ascii"\nprint(toLower("a甲"))',
         b"expected an ASCII string"),
        ("float-nan", "print(JSON.stringify([1.5,0/0]))", b"JSON.stringify expects finite numbers"),
        ("float-infinite", "print(JSON.stringify({n:1/0}))", b"JSON.stringify expects finite numbers"),
        ("float-mixed", "print(i64(2)+0.5)", b"i64 and f64 require an explicit conversion"),
        ("float-division", "print(1/i64(2))", b"i64 and f64 require an explicit conversion"),
        ("float-implicit", "const x:f64=i64(1)", b"i64 and f64 require an explicit conversion"),
        ("float-invalid", 'print(f64("1.5"))', b"expected a number"),
        ("float-nan32", "print(i32(0/0))", b"expected an in-range i32 integer"),
        ("float-nan64", "print(i64(0/0))", b"expected an in-range i64 integer"),
        ("float-fraction", "print(i32(-1.25))", b"expected an in-range i32 integer"),
        ("float-index", "print([1][0.25])", b"array index must be an integer"),
        ("float-index-write", "let a=[1]\na[1/0]=2", b"array index must be an integer"),
        ("float-bounds", "print([1][1e100])", b"index out of bounds"),
        ("float-char", 'print("x"[0/0])', b"string index must be an integer"),
        ("float-slice", 'print("x".slice(0,0.5))', b"slice bounds must be integers"),
        ("float-slice-large", 'print("x".slice(0,1e100))', b"slice bounds out of range"),
        ("long-add", "print(9223372036854775807+1)", b"i64 overflow"),
        ("long-sub", "print(-9223372036854775808-1)", b"i64 overflow"),
        ("long-mul", "print(2*4611686018427387904)", b"i64 overflow"),
        ("long-neg", "const x=-9223372036854775808\nprint(-x)", b"i64 overflow"),
        ("long-rem", "print(i64(4)%0)", b"remainder by zero"),
        ("long-shift", "print(1<<i64(64))", b"shift count must be in 0..63"),
        ("long-negative", "print(i64(1)>>>-1)", b"shift count must be in 0..63"),
        ("long-shift-high", "print(1>>4294967296)", b"shift count must be in 0..63"),
        ("long-mixed", 'print(JSON.parse("1.5")+i64(4))', b"i64 and f64 require an explicit conversion"),
        ("long-narrow", "print(i32(2147483648))", b"expected an in-range i32 integer"),
        ("long-fraction", 'print(i64(JSON.parse("1.5")))', b"expected an in-range i64 integer"),
        ("long-range", 'print(i64(JSON.parse("9223372036854775808.0")))', b"expected an in-range i64 integer"),
        ("long-field", "class C(n:i64)\nconst c=C(0)\nc.n=false", b"expected an in-range i64 integer"),
        ("narrow-field", "class C(n:i32)\nconst c=C(0)\nc.n=i64(5)", b"type mismatch"),
        ("narrow-assign", "let x:i32=1\nx=i64(1)", b"type mismatch"),
        ("json-type", "print(JSON.parse(1))", b"JSON.parse expects one string"),
        ("json-key", r"""print(JSON.parse('{"a":1,"\\u0061":}'))""",
         b"JSON.parse at byte 15: duplicate object key"),
        ("json-tail", """print(JSON.parse('"京"x'))""", b"JSON.parse at byte 5: trailing input"),
        ("json-mixed", 'print(JSON.parse("2147483648")==JSON.parse("1.0"))',
         b"i64 and f64 require an explicit conversion"),
        ("json-push", 'JSON.parse("[]").push(1)', b"requires a dynamic array"),
        ("json-pop", 'JSON.parse("[0]").pop()', b"requires a dynamic array"),
        ("json-read-limit", 'let s=" "\nfor i in 0..24 { s+=s }\nprint(JSON.parse(s+"0"))',
         b"JSON input exceeds 16 MiB"),
        ("json-read-depth", 'let s="["\nfor i in 0..6 { s+=s }\nprint(JSON.parse(s+"["))',
         b"JSON.parse at byte 64: nesting limit exceeded"),
        ("json-read-values", 'let s="1,"\nfor i in 0..18 { s+=s }\nprint(JSON.parse("["+s+"0]"))',
         b"value limit exceeded"),
        ("key-literal", 'const a={x:1}\nJSON.parse("0")\nprint(a["x"])', b"type mismatch"),
        ("json-depth", 'let a={}\nfor i in 0..64 { a={x:a} }\nprint(JSON.stringify(a))',
         b"JSON.stringify nesting limit exceeded"),
        ("json-visits", 'let a={}\nfor i in 0..17 { a={x:a,y:a} }\nprint(JSON.stringify({a,b:1}))',
         b"JSON.stringify value limit exceeded"),
        ("json-bytes", 'let s="a"\nfor i in 0..24 { s+=s }\nprint(JSON.stringify(s))',
         b"JSON output exceeds 16 MiB"),
        ("pattern-type", "const {length}=[1]", b"object destructuring requires an object or struct"),
        ("method", "class A { run(n) => n }\nprint(A().run())", b"wrong argument count"),
        ("badorder", "class A { compareTo(other) => false }\nprint(A() < A())", b"type mismatch"),
        ("classarg", "class A\nclass B\nfn f(a:A)=>1\nprint(f(B()))", b"type mismatch"),
        ("nullarg", "fn f(n:i32=1)=>n\nprint(f(null))", b"type mismatch"),
        ("shift", "print(1 << 32)", b"shift count"),
        ("negative", "print(1 >>> -1)", b"shift count"),
        ("minrem", "print(-2147483648 % -1)", b"i32 overflow"),
        ("zero", "print(9 % 0)", b"remainder by zero"),
        ("negate", "let x = -2147483648\nprint(-x)", b"i32 overflow"),
        ("mul", "print(65536 * 65536)", b"i32 overflow"),
        ("minus", "print(-2147483648 - 1)", b"i32 overflow"),
        ("plus", "print(2147483647 + 1)", b"i32 overflow"),
        ("argtype", "fn f(x:i32)=>x\nprint(f('a'))", b"type mismatch"),
        ("rettype", "fn f():bool=>1\nprint(f())", b"type mismatch"),
        ("depth", "fn f(n:i32):i32 => n == 0 ? 0 : 1 + f(n-1)\nprint(f(500000))",
         b"call depth exceeded"),
        ("early", "fn f() => x\nprint(f())\nconst x = 42", b"cannot access 'x' before initialization"),
        ("below", "print([1][-1])", b"index out of bounds"),
        ("above", "const xs = [1]\nxs[1] = 2", b"index out of bounds"),
        ("pop", "const xs: i32[] = []\nprint(xs.pop())", b"cannot pop an empty array"),
        ("arraytype", "fn f(xs:i32[])=>xs.length\nprint(f(1))", b"type mismatch"),
        ("arena", "const xs: i32[] = []\nfor i in 0..2000000 { xs.push(i) }",
         b"native arena exhausted"),
        ("byte", 'import {utf8ByteAt} from "std.unicode"\nprint(utf8ByteAt("甲",3))',
         b"byte index out of bounds"),
        ("character", 'print("甲🙂"[2])', b"index out of bounds"),
        ("reverse", 'print("ab".slice(2,1))', b"slice bounds out of range"),
        ("past", 'print("🙂".slice(0,2))', b"slice bounds out of range"),
        ("start", 'print("a".slice(-1,1))', b"slice bounds out of range"),
        ("ascii", 'import {codeAt} from "std.ascii"\nprint(codeAt("a甲",0))',
         b"expected an ASCII string"),
        ("textorder", 'print("a" < "b")', b"type mismatch"),
        ("joinlimit", 'let x="xx"\nfor i in 0..24 { x += x }', b"native arena exhausted"),
    ]:
        path = f"error-{name}.jx"
        (out / path).write_text(source)
        products = native_build(out, host, stages, path, name)
        # The same allocation must succeed with room to grow, and fail
        # predictably only when the OS denies expansion.
        limit = 8 if name in ("arena", "joinlimit") else None
        if limit:
            require(run(out, [products[0]]) == (b"", b""), f"{name}: arena did not grow")
        results = [run(out, [exe], 1, address_mib=limit) for exe in products]
        require(len(set(results)) == 1 and results[0][0] == b"" and error in results[0][1],
                f"{name}: native runtime errors {results}")
        if name.startswith(("json-", "ascii-", "long-", "float-")) or name in ("shift", "negative", "minrem", "has-key", "has-target"):
            obj = out / f"{name}.jxb"
            run(out, [stages[0], path, obj])
            require(error in run(out, [host, "run", obj], 1)[1], f"{name}: bytecode")
    for source, error in [
        ("print(undefined)", b"'undefined' was removed, use null"),
        ("print(9223372036854775808)", b"integer literal outside i64 range"),
        ("print(-9223372036854775809)", b"integer literal outside i64 range"),
        ("print('hi'.slice(0))", b"unsupported native method"),
    ]:
        (out / "unsupported-native.jx").write_text(source)
        for compiler in stages:
            dest = out / "rejected.jxe"
            _, err = run(out, [compiler, "unsupported-native.jx", dest, "--native"], 1)
            require(error in err and not dest.exists(), f"{source}: {err!r}")
    # Like the seed VM, both backends report a missing property when it is
    # read. Native can already reject a method no shape in this program has.
    for name, access, reason in [
        ("storage", "Stack<i32>()._items", b"property '_items' not found"),
        ("helper", "Map<i32,string>()._find(1)", b"_find"),
    ]:
        path = f"private-{name}.jx"
        (out / path).write_text(COLLECTION_IMPORT + f"print({access})")
        obj = out / f"private-{name}.jxb"
        run(out, [stages[0], path, obj])
        stdout, stderr = run(out, [host, "run", obj], 1)
        require(not stdout and reason in stderr, f"{access}: {stderr!r}")
        if name == "storage":
            for exe in native_build(out, host, stages, path, f"private-{name}"):
                stdout, stderr = run(out, [exe], 1)
                require(not stdout and reason in stderr, f"{access}: native {stderr!r}")
            continue
        for compiler in stages:
            dest = out / "private.jxe"
            _, err = run(out, [compiler, path, dest, "--native"], 1)
            require(reason in err and not dest.exists(), f"{access}: {err!r}")
    print("Native runtime failures and unsupported features checked")


def bootstrap(seed, out, native_only=False):
    out.mkdir()
    src = out / "compiler"
    src.mkdir()
    sources = sorted((ROOT / "compiler").glob("*.jx"))
    for path in sources:
        shutil.copyfile(path, src / path.name)
    native = native_generations(seed, out)
    native_formatter(seed, out, native)
    native_storage(seed, out, native)
    native_growth(out, native)
    native_json(seed, out, native)
    native_json_input(seed, out, native)
    (out / "wide.jx").write_text(INT64)
    expected = run(out, [seed, "run", "wide.jx"])
    wide = standalone(out, native, out / "wide.jx")
    require(run(out, [wide]) == expected, "native signed integer arithmetic")
    print("Native i64 arithmetic and typed assignments match the seed")
    (out / "floating.jx").write_text(FLOAT64)
    floating = standalone(out, native, out / "floating.jx")
    require(run(out, [floating]) == run(out, [seed, "run", "floating.jx"]), "native f64")
    source = out / "mean.jx"
    shutil.copyfile(ROOT / "examples/json_mean.jx", source)
    mean = standalone(out, native, source)
    source.unlink()
    require(run(out, [mean, "[1,2,3.75]"]) == (b'{"count":3,"mean":2.25}\n', b""),
            "floating literals must preserve argv and process slots")
    require(run(out, [mean, "[]"], 2) == (b"", b"expected at least one sample\n"), "empty input")
    print("Native f64 arithmetic, JSON and process arguments verified")
    (out / "points.jx").write_text("export struct Point { x:i32, y:i32 }\n")
    (out / "records.jx").write_text(RECORDS)
    records = standalone(out, native, out / "records.jx")
    require(run(out, [records]) == run(out, [seed, "run", "records.jx"]), "native records")
    print("Native structs, nested typed arrays and JSON binding match the seed")
    (out / "scores.jx").write_text(
        "export fn score({value:n},[a,b]:[i32;2],base:i32=n+a,factor:i32=b)=>base*factor\n")
    (out / "patterns.jx").write_text(PATTERNS)
    patterns = standalone(out, native, out / "patterns.jx")
    require(run(out, [patterns]) == run(out, [seed, "run", "patterns.jx"]), "native patterns")
    print("Native loop and parameter patterns, named arguments and defaults match the seed")
    (out / "left.jx").write_text(
        "const k=10\nexport class Box { pack(x,z=k,y=0)=>[x,z,y] }\n")
    (out / "right.jx").write_text(
        "const k=20\nclass Box { pack(y,x,z=k)=>[y,x,z] }\nexport fn make()=>Box()\n")
    (out / "named-methods.jx").write_text(NAMED_METHODS)
    methods = standalone(out, native, out / "named-methods.jx")
    require(run(out, [methods]) == run(out, [seed, "run", "named-methods.jx"]), "named methods")
    print("Named method dispatch, receiver order and tail calls match the seed")
    (out / "tickets.jx").write_text(TICKETS)
    (out / "class-literals.jx").write_text(CLASS_LITERALS)
    literals = standalone(out, native, out / "class-literals.jx")
    require(run(out, [literals]) == run(out, [seed, "run", "class-literals.jx"]), "class literals")
    print("Native class literals, field order and member scopes match the seed")
    (out / "inherit-base.jx").write_text(INHERIT_BASE)
    (out / "inherit.jx").write_text(INHERIT)
    inherit = standalone(out, native, out / "inherit.jx")
    require(run(out, [inherit]) == run(out, [seed, "run", "inherit.jx"]), "inheritance")
    print("Native inheritance, lexical super and dynamic dispatch match the seed")
    (out / "contract.jx").write_text(CONTRACT)
    for stem, text in [("contracts", INTERFACES), ("graphs", GRAPHS)]:
        source = out / f"{stem}.jx"
        source.write_text(text)
        exe = standalone(out, native, source)
        require(run(out, [exe]) == run(out, [seed, "run", source]), stem)
    print("Interfaces, live iteration, mixed tail calls and shared graphs match the seed")
    (out / "shelf.jx").write_text(SHELF)
    (out / "known.input").write_text("京都")
    for stem, text in [("containers", CONTAINERS), ("paired", PAIRED)]:
        source = out / f"{stem}.jx"
        source.write_text(text)
        exe = standalone(out, native, source)
        require(run(out, [exe]) == run(out, [seed, "run", source]), stem)
    print("Collection aliases, hash growth, UTF-8 keys and guarded paired results match the seed")
    (out / "generics.jx").write_text(GENERICS)
    generics = standalone(out, native, out / "generics.jx")
    require(run(out, [generics]) == run(out, [seed, "run", "generics.jx"]), "generics")
    print("Generic class specialization, scalar inference and named arguments match the seed")
    (out / "factory.jx").write_text(FACTORY)
    (out / "callbacks.jx").write_text(CALLBACKS)
    callbacks = standalone(out, native, out / "callbacks.jx")
    require(run(out, [callbacks]) == run(out, [seed, "run", "callbacks.jx"]), "callbacks")
    print("Closures, shared cells, lexical shadowing and tail call isolation match the seed")
    (out / "parts.jx").write_text(PARTS)
    (out / "compose.jx").write_text(COMPOSE)
    composed = standalone(out, native, out / "compose.jx")
    require(run(out, [composed]) == run(out, [seed, "run", "compose.jx"]), "composition")
    print("Private components, constructor order and forwarded tail calls match the seed")
    (out / "cleanup-lib.jx").write_text(CLEANUP_LIB)
    (out / "cleanups.jx").write_text(CLEANUPS)
    cleanups = standalone(out, native, out / "cleanups.jx")
    require(run(out, [cleanups]) == run(out, [seed, "run", "cleanups.jx"]), "cleanup order")
    print("Native cleanup captures, lexical exits and recursive returns match the seed")
    source = out / "exceptions.jx"
    source.write_text(EXCEPTIONS)
    caught = standalone(out, native, source)
    require(run(out, [caught]) == (CAUGHT, b""), "native exception handling")
    # The release seed need only compile the compiler, not know these APIs.
    source = out / "platform.jx"
    source.write_text(PLATFORM)
    platform = standalone(out, native, source)
    check_platform(out, [platform])
    directory = out / "directory-count.jx"
    shutil.copyfile(ROOT / "examples/directory_count.jx", directory)
    counter = standalone(out, native, directory)
    with TemporaryDirectory(dir=out) as sample:
        root = Path(sample)
        (root / ".hidden").touch()
        (root / "子目录").mkdir()
        (root / "子目录/child").touch()
        require(run(root, [counter]) == (b"2\n", b""), "count only immediate entries")
    print("Native paths, directory operations, environment, PID and child status verified")
    math_cases = [
        ("math-contract", MATH, MATH_OUTPUT),
        # No floating-point literals or conversions to enable helpers implicitly.
        ("math-integers", 'import {abs,isOdd,min} from "std.math"\nprint(abs(-5),isOdd(3),min(-2,1))',
         b"5 true -2\n"),
        ("math-promote", 'import {sqrt} from "std.math"\nprint(sqrt(2))', b"1.4142135623730951\n"),
        ("math", (ROOT / "examples/math.jx").read_text(), b"62 12\n100 0\n"),
        ("elementary", (ROOT / "examples/elementary.jx").read_text(),
         b"1.5707963267948966 1 1\n0.00000000000000000001\n10 1024\n"),
    ]
    # A relative import must never share the built-in module's identity.
    (out / "std.bytes.jx").write_text(LOCAL_BYTES)
    byte_cases = [
        ("bytes-contract", BYTES, BYTES_OUTPUT),
        ("text_bytes", (ROOT / "examples/text_bytes.jx").read_text(), "[甲🙂, 乙] 3\n7 true\n".encode()),
        # Enable wide results and text search without unrelated helpers.
        ("unsigned-only", "print(u8(1),u16(2),u32(1)<<32)", b"1 2 4294967296\n"),
        ("find-only", 'import {find} from "std.string"\nprint(find("甲🙂乙","乙"))', b"2\n"),
    ]
    library_cases = math_cases + byte_cases + REGEX_NUMERIC_CASES + [
        ("tui-contract", TUI, TUI_OUTPUT),
        ("tui-redirected", TUI_REDIRECTED, TUI_REDIRECTED_OUTPUT),
        # Integer inputs must also work without floating-point literals enabling helpers.
        ("tui-integers", r'''import {gauge,chart,wireframe} from "std.tui"
print(gauge(1,8))
print(chart([1,-1,2,-2],"bar",2,2))
print(wireframe([-1,0,0,1,0,0],[0,1],0,0,5,3)=="     \no+++o\n     ")
''', b"[#] 100%\n##\n##\ntrue\n"),
        ("time-random", TIME_RANDOM, TIME_RANDOM_OUTPUT),
        ("deep", DEEP, DEEP_OUTPUT),
        # One root array and 65535 scalar pairs reach the budget exactly.
        ("deep-limit", DEEP_LIMIT, DEEP_LIMIT_OUTPUT),
    ]
    for stem, text, expected in library_cases:
        source = out / f"{stem}.jx"
        source.write_text(text)
        exe = standalone(out, native, source)
        require(run(out, [exe]) == (expected, b""), f"native standard library: {stem}")
    print("Native std.math widths, signed zeros, rounding, NaN and caught errors verified")
    print("Native UTF-8 validation, Unicode search, byte order and unsigned bounds verified")
    print("Native regex captures, replacements, stable statistics, matrix and FFT results verified")
    print("Native std.tui layout, controls, charts and rotated wireframes verified")
    check_tui(out, lambda source: [standalone(out, native, source)])
    print("Native std.tui keyboard, mouse, dashboard and terminal restoration verified")
    clocks = out / "clocks.jx"
    clocks.write_text(CLOCKS)
    clock_program = standalone(out, native, clocks)
    check_clocks(out, [clock_program])
    print("Native UTC, clocks, RandomV1, secureI32 and bounded deep comparison verified")
    net_src = out / "net-contract.jx"
    net_src.write_text('''import {
    resolve, tcpListen, tcpConnect, tcpAccept, tcpSend, tcpReceive,
    udpBind, udpSendTo, udpReceive, localPort, peerHost, peerPort,
    tcpShutdownWrite, closeSocket
} from "std.net"
print(resolve("127.0.0.1"))
const listener = tcpListen("127.0.0.1", 0)
defer closeSocket(listener)
const port = localPort(listener)
const client = tcpConnect("127.0.0.1", port, 1000)
defer closeSocket(client)
const server = tcpAccept(listener, 1000)
defer closeSocket(server)
print(port > 0, listener, client != null, server != null)
if client != null ? server != null : false {
    print(peerHost(client), peerPort(client) == port, peerHost(server), peerPort(server) == localPort(client))
    print(tcpSend(client, [40, 2], 1000), tcpShutdownWrite(client))
    print(tcpReceive(server, 16, 1000), tcpReceive(server, 16, 1000))
}
const u1 = udpBind("127.0.0.1", 0)
const u2 = udpBind("127.0.0.1", 0)
defer closeSocket(u1)
defer closeSocket(u2)
print(udpSendTo(u2, "127.0.0.1", localPort(u1), [0, 255], 1000))
const pkt = udpReceive(u1, 16, 1000)
if pkt != null { print(pkt.host, pkt.port == localPort(u2), pkt.bytes) }
print(closeSocket(u1), closeSocket(u1))
''')
    net_exe = standalone(out, native, net_src)
    require(run(out, [net_exe]) == run(out, [seed, "run", net_src]), "native std.net")
    print("Native std.net resolve, TCP and UDP loopback verified")
    shutil.copyfile(ROOT / "examples/protobuf/route.proto", out / "route.proto")
    proto_src = out / "proto-contract.jx"
    shutil.copyfile(ROOT / "examples/protobuf/main.jx", proto_src)
    proto_exe = standalone(out, native, proto_src)
    require(run(out, [proto_exe]) == run(out, [seed, "run", proto_src]), "native protobuf")
    print("Native .proto import and Protobuf codec verified")
    (out / "borrow-ops.jx").write_text(BORROW_OPS)
    (out / "borrow-other.jx").write_text(BORROW_OTHER)
    for filename, text in BORROW_NOMINAL_MODULES.items():
        (out / filename).write_text(text)
    borrow_examples = [
        ("borrows-contract", (ROOT / "examples/borrows.jx").read_text(), b"3 [11, 7, 42] 42\n"),
        ("borrow_calls-contract", (ROOT / "examples/borrow_calls.jx").read_text(), b"22 15\n42\n"),
        ("ranges-contract", (ROOT / "examples/ranges.jx").read_text(), b"5 [3, 4, 1, 2, 5]\n"),
    ]
    borrow_cases = borrow_examples + [
        ("borrow-bounds", BORROW_BOUNDS, BORROW_BOUNDS_OUTPUT),
        ("borrow-conflicts", BORROW_CONFLICTS, BORROW_CONFLICTS_OUTPUT),
        ("borrow-resize", BORROW_RESIZE, BORROW_RESIZE_OUTPUT),
        ("borrow-loops", BORROW_LOOPS, BORROW_LOOPS_OUTPUT),
        ("borrow-control", BORROW_CONTROL, BORROW_CONTROL_OUTPUT),
        ("borrow-imports", BORROW_IMPORTS, BORROW_IMPORTS_OUTPUT),
        ("borrow-import-guards", BORROW_IMPORTED_GUARDS, BORROW_IMPORTED_GUARDS_OUTPUT),
        ("borrow-effects", BORROW_EFFECTS, BORROW_EFFECTS_OUTPUT),
        ("borrow-nominal", BORROW_NOMINAL, BORROW_NOMINAL_OUTPUT),
        ("borrow-field-guards", BORROW_FIELD_GUARDS, BORROW_FIELD_GUARDS_OUTPUT),
        ("borrow-dynamic", BORROW_DYNAMIC, BORROW_DYNAMIC_OUTPUT),
        ("borrow-nested", BORROW_NESTED, BORROW_NESTED_OUTPUT),
        ("borrow-patterns", BORROW_PATTERNS, BORROW_PATTERNS_OUTPUT),
        ("borrow-last-use", BORROW_LAST_USE, BORROW_LAST_USE_OUTPUT),
    ]
    for case in borrow_cases:
        stem, text, expected = case
        source = out / f"{stem}.jx"
        source.write_text(text)
        # The old native-only seed predates try/catch.
        if not native_only or case in borrow_examples:
            require(run(out, [seed, "run", source]) == (expected, b""), f"VM {stem}")
        if not native_only:
            # Check the production compiler independently of the self-hosted ELF.
            production = out / f"{stem}-production"
            run(out, [seed, "build", source, "-o", production])
            require(run(out, [production]) == (expected, b""), f"production ELF {stem}")
        exe = standalone(out, native, source)
        require(run(out, [exe]) == (expected, b""), f"native {stem}")
    print("Native scoped borrows and borrow-call helpers verified")
    print("Native borrow admission, relative bounds and dynamic overlap verified")
    print("Native loop borrows and array resize guards verified")
    print("Native imported borrow helpers, aliases and projections verified")
    print("Native nominal field and array projections verified")
    print("Native dynamic borrow checks and pattern bindings verified")
    if native_only:
        return
    for name in (*SAMPLES, "modules/lexer", "modules/pairs", "modules/user"):
        dest = Path(f"examples/{name}.jx")
        (out / dest.parent).mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / dest, out / dest)
    (out / "fixture.jx").write_text(FIXTURE)
    (out / "extra.jx").write_text(EXTRA)
    (out / "control.jx").write_text(CONTROL)
    (out / "boundaries.jx").write_text(BOUNDARIES)
    (out / "arrays.jx").write_text(ARRAYS)
    (out / "strings.jx").write_text(STRINGS)
    (out / "classes.jx").write_text(CLASSES)
    (out / "objects.jx").write_text(OBJECTS)
    (out / "json-write.jx").write_text(JSON_WRITE)
    (out / "json-read.jx").write_text(JSON_READ)
    (out / "unicode-ops.jx").write_text(UNICODE)
    # Exceed the former 8192-instruction budget without adding deep expressions.
    (out / "large.jx").write_text("let x = 0\n" + "x += 1\n" * 2100 + "print(x)\n")
    (out / "labels.jx").write_text('export fn mark(i: i32): i32 { print("mark", i); return i }')
    (out / "dir").mkdir()
    host = out / "jxb"
    subprocess.run(["rustc", "--edition", "2024", "-Dwarnings", "-O", "-Cstrip=symbols",
                    "--target", "x86_64-unknown-linux-musl", "compiler/host/main.rs", "-o", host],
                   cwd=ROOT, check=True, timeout=120)

    run(out, [host, "link", "native1.jxe", "linked-native"])
    compare([out / "linked-native", native[0]])
    images, compilers = [], []
    driver = [seed, "run", DRIVER, "--"]
    for i in range(1, 4):
        image = out / f"stage{i}.jxb"
        compiler = out / f"stage{i}"
        require(run(out, [*driver, DRIVER, image], timeout=SEED_TIMEOUT if i == 1 else 120)
                == (b"", b""), "unexpected compiler output")
        run(out, [host, "link", image, compiler])
        images.append(image)
        compilers.append(compiler)
        driver = [compiler]
    image = compare(images)
    binary = compare(compilers)
    require(image.startswith(b"JXB1\n") and binary.startswith(b"\x7fELF"), "invalid images")
    print(f"Stage 1/2/3 identical: {len(image)} bytes JXB, {len(binary)} bytes ELF")
    print("ELF SHA-256", hashlib.sha256(binary).hexdigest())

    # The generated compilers run in the source-only fixture, with no PATH,
    # no seed compiler, no Rust sources and no Rust toolchain in that directory.
    stages = compilers[:2] + native[:2]
    for i, compiler in enumerate(native):
        path = out / f"native{i+1}.jxb"
        run(out, [compiler, DRIVER, path])
        require(path.read_bytes() == image, "native compiler changed JXB1")
    run(out, [compilers[1], DRIVER, "cross.jxe", "--native"])
    compare([out / "cross.jxe", out / "native1.jxe"])
    print("Native and bytecode compilers agree on both compiler images")
    join_boundaries(out, host, native[-1], compilers[-1])
    native_capacity(out, host, native[-1], compilers[-1])

    def build(source, stem, drivers=stages):
        files = []
        for i, compiler in enumerate(drivers):
            path = out / f"{stem}-{i}.jxb"
            run(out, [compiler, source, path])
            files.append(path)
        compare(files)
        return files

    for obj in build("platform.jx", "platform", compilers + native):
        check_platform(out, [host, "run", obj])
    for exe in native_build(out, host, compilers, "platform.jx", "platform"):
        compare([platform, exe])
        check_platform(out, [exe])
    print("Three native and bytecode compiler generations agree on Linux platform services")
    for stem, _, expected in library_cases + borrow_cases:
        source = out / f"{stem}.jx"
        for obj in build(source, stem, compilers + native):
            require(run(out, [host, "run", obj]) == (expected, b""), f"JXB output: {obj}")
        for exe in native_build(out, host, compilers, source, stem):
            compare([out / stem, exe])
            require(run(out, [exe]) == (expected, b""), f"cross-compiled output: {exe}")
    print("Three native and bytecode compiler generations agree on scoped borrows and ranges")
    print("Three native and bytecode compiler generations agree on loop borrows and array resizing")
    print("Three native and bytecode compiler generations agree on imported borrow helpers")
    print("Three native and bytecode compiler generations agree on nominal field and array projections")
    print("Three native and bytecode compiler generations agree on dynamic borrows and pattern bindings")
    print("Three native and bytecode compiler generations agree on all 32 std.math functions")
    print("Three native and bytecode compiler generations agree on std.bytes, find and u8/u16/u32")
    print("Three native and bytecode compiler generations agree on std.regex and std.numeric")
    print("Three native and bytecode compiler generations agree on all six std.tui renderers")

    def build_tui(source):
        objects = build(source, source.stem, compilers + native)
        executables = native_build(out, host, compilers, source, source.stem)
        compare([out / source.stem, *executables])
        return [host, "run", objects[0]]

    check_tui(out, build_tui)
    print("Three native and bytecode compiler generations agree on interactive std.tui")
    for obj in build(clocks, "clocks", compilers + native):
        check_clocks(out, [host, "run", obj])
    for exe in native_build(out, host, compilers, clocks, "clocks"):
        compare([clock_program, exe])
        check_clocks(out, [exe])
    print("Three native and bytecode compiler generations verified std.time, std.random and std.compare")

    fixtures = ("extra", "control", "boundaries", "arrays", "strings", "classes",
                "objects", "json-write", "json-read", "wide", "floating", "records", "patterns", "named-methods",
                "class-literals", "inherit", "contracts", "graphs", "containers", "paired", "generics", "callbacks", "compose", "cleanups", "large", "unicode-ops")
    programs = (*SAMPLES, *fixtures)
    for name in programs:
        path = f"{name}.jx" if name in fixtures else f"examples/{name}.jx"
        name = name.replace("/", "-")
        expected = run(out, [seed, "run", path])
        products = []
        for i, obj in enumerate(build(path, name)):
            exe = out / f"{name}-{i}"
            run(out, [host, "link", obj, exe])
            products.append(exe)
            require(run(out, [exe]) == expected, f"execution differs for {name}")
        compare(products)
        for exe in native_build(out, host, stages, path, name):
            require(run(out, [exe]) == expected, f"native execution differs for {name}")
        if name == "objects":
            print("Dynamic objects, destructuring and JSON.has match the seed")
    print(f"{len(programs)} JXB and {len(programs)} native executions match the seed")
    for obj in build("exceptions.jx", "exceptions"):
        require(run(out, [host, "run", obj]) == (CAUGHT, b""), "caught JXB exceptions")
    for exe in native_build(out, host, stages, "exceptions.jx", "exceptions"):
        require(run(out, [exe]) == (CAUGHT, b""), "caught native exceptions")
    # Leaving the inner handler must not catch its own rethrow. A later
    # failed cleanup must not replace or duplicate the unhandled message.
    (out / "uncaught.jx").write_text('''fn fail(){throw "later"}
defer fail()
errdefer print("final")
try {throw "root"} catch(e) {throw e+"!"}
''')
    outputs = [[host, "run", obj] for obj in build("uncaught.jx", "uncaught")]
    outputs.extend([exe] for exe in native_build(out, host, stages, "uncaught.jx", "uncaught"))
    for command in outputs:
        stdout, stderr = run(out, command, 1)
        require(stdout == b"final\n" and stderr.endswith(b"root!\n")
                and len(stderr.splitlines()) == 1, f"uncaught: {stdout!r} {stderr!r}")
    print("Exceptions, rethrows, cleanup precedence and handler lifetimes verified")
    typed_failures(seed, out, host, stages)
    runtime_messages(seed, out, host, stages)
    literal_spread(seed, out, host, stages)
    variadic_calls(seed, out, host, stages)
    nullish_calls(seed, out, host, stages)
    logical_calls(seed, out, host, stages)
    nullable_calls(seed, out, host, stages)
    nullable_imports(seed, out, host, stages)
    inferred_returns(seed, out, host, stages)
    nullable_reads(seed, out, host, stages)
    nullable_writes(seed, out, host, stages)
    nullable_call_writes(seed, out, host, stages)
    nullable_spreads(seed, out, host, stages)
    nullable_rest_writes(seed, out, host, stages)
    nullable_rest_sources(seed, out, host, stages)
    resource_handles(seed, out, host, stages)
    handle_lifetimes(seed, out, host, stages)
    handle_rebinding(seed, out, host, stages)
    shared_bindings(seed, out, host, stages)
    returned_handles(seed, out, host, stages)
    branch_handles(seed, out, host, stages)
    forwarded_handles(seed, out, host, stages)
    lambda_expressions(seed, out, host, stages)
    scan_workers(seed, out, host, stages)
    map_workers(seed, out, host, stages)
    plan_workers(seed, out, host, stages)
    pattern_order(seed, out, host, stages)
    class_scope_failures(seed, out, host, stages)
    method_failures(seed, out, host, stages)
    cleanup_failures(seed, out, host, stages)
    native_failures(out, host, stages)

    inputs = [f"compiler/{path.name}" for path in sources]
    native_services(seed, out, host, stages)
    native_frontend(seed, out, host, stages, inputs)
    run(out, [compilers[1], "compiler/fmt.jx", "fmt-cross.jxe", "--native"])
    compare([out / "fmt-cross.jxe", out / "fmt.jxe"])
    (out / "ugly.jx").write_text("const   名=  1+2\nprint(名)\n")
    for name, arguments in [("main", inputs), ("fmt", ["ugly.jx"])]:
        source = f"compiler/{name}.jx"
        expected = run(out, [seed, "run", source, "--", *arguments])
        for obj in build(source, name):
            require(run(out, [host, "run", obj, *arguments]) == expected, f"tool mismatch: {name}")
    print(f"Frontend on {len(inputs)} compiler files and formatter output match the seed")

    for name, (source, reason) in ERRORS.items():
        filename = f"{name}.jx"
        (out / filename).write_text(source)
        dest = out / "invalid.jxb"
        errors = []
        if name in CLASS_ERRORS or name in CHECK_ERRORS:
            command = "check" if name in CHECK_ERRORS else "run"
            stdout, stderr = run(out, [seed, command, filename], 1)
            require(not stdout and reason.encode() in stderr, f"{name}: seed {stderr!r}")
        for compiler in stages:
            stdout, stderr = run(out, [compiler, filename, dest], 1)
            require(not stdout and reason.encode() in stderr and not dest.exists(),
                    f"{name}: unexpected diagnostics {stdout!r} {stderr!r}")
            errors.append(stderr)
        require(len(set(errors)) == 1, f"diagnostics differ for {name}")
    print(f"{len(ERRORS)} matching compilation errors without publication")

    for name, source, reason in [
        ("overflow", "print(2147483647 + 1)", b"i32 overflow"),
        ("index", "print([1][1])", b"index out of bounds"),
        ("badarg", "fn f(x:i32)=>x\nprint(f('a'))", b"expected i32"),
        ("badret", "fn f():bool=>1\nprint(f())", b"expected bool"),
        ("badpattern", "const {length}=[1]", b"object destructuring requires an object"),
        ("badfield", "class A(x)\nconst obj={}\nA(1).newKey=1", b"property 'newKey' not found"),
        # Like the seed VM, dynamic calls and host functions name what they expect.
        ("badmethod", "class C { m(a) => a }\nfn call(o) => o.m(1, 2)\nprint(call(C()))", b"'m' expects 1 argument, got 2"),
        ("badcode", 'import {codeAt} from "std.ascii"\nprint(codeAt(1,0))', b"codeAt expects a string and an i32 index"),
        ("badascii", 'import {isAscii} from "std.ascii"\nprint(isAscii(1))', b"isAscii expects a string"),
        ("badsubmit", 'import {buffer,borrowRead} from "std.resource"\nimport {slot,submit} from "std.task"\n'
                      "submit(slot(),borrowRead(buffer(1)))", b"submit expects a task slot and a buffer"),
        ("badincrement", "let s = '3'\ns++", b"expected a number"),
    ]:
        path = f"{name}.jx"
        (out / path).write_text(source)
        if name.startswith(("badmethod", "badcode", "badascii", "badsubmit", "badincrement")):
            _, diagnostic = run(out, [seed, "run", path], 1)
            require(reason in diagnostic, f"{name}: seed {diagnostic!r}")
        errors = [run(out, [host, "run", obj], 1) for obj in build(path, name)]
        require(len(set(errors)) == 1 and reason in errors[0][1], name)

    print("11 matching JXB1 runtime errors checked")

    for body, reason in [
        ("undefined\nret", b"invalid instruction"),
        ("null\nmethod f 0 :x\nret", b"invalid argument labels"),
        ("null\nret\nfn m.A.f 1 1 :x,y\nnull\nret", b"invalid parameter labels"),
        ("jump 42\nret", b"invalid jump"),
        ("protect 42\nret", b"invalid jump"),
        ("null\nprotect 3\nthrow\nret", b"nonempty stack at try entry"),
        ("throw\nret", b"expected one throw operand"),
        ("protect 3\nnull\nret\nret", b"pending cleanup"),
        ("protect 4\nleave 1\njump 4\nnull\nret", b"unbalanced return"),
        ("drop\nret", b"stack underflow"),
        ("text x\nobject 1\nret", b"stack underflow"),
        ("true\nunless 3\ntrue\njump 3\nnull\nret", b"inconsistent stack"),
        ("call missing 0\nret", b"unknown function"),
        ("defer missing 0\nleave 1\nnull\nret", b"unknown function"),
        ("leave 1\nnull\nret", b"cleanup stack underflow"),
        ("defer entry 0\nnull\nret", b"pending cleanup"),
        ("true\nunless 3\nerrdefer entry 0\nraise test\nnull\nret", b"inconsistent stack"),
    ]:
        malformed = out / "malformed.jxb"
        malformed.write_text("JXB1\nfn entry 0 0\n" + body + "\n")
        bad_output = out / "malformed"
        _, err = run(out, [host, "link", malformed, bad_output], 1)
        require(reason in err and not bad_output.exists(), f"bad image {err!r}")
    existing = out / "occupied"
    existing.write_bytes(b"old")
    for compiler in stages:
        _, err = run(out, [compiler, DRIVER, existing], 1)
        require(b"AlreadyExists" in err, "did not reject existing file")
    run(out, [host, "link", images[0], existing], 1)
    obj = out / "answer-0.jxe"
    run(out, [host, "link", obj, existing], 1)
    run(out, [host, "run", obj], 1)
    raw = obj.read_bytes()
    for bad in [raw[:-2] + b"\n", raw[:-3] + b"zz\n", raw[:-3] + b"\n",
                raw.replace(b"7f454c46", b"00000000", 1),
                raw.replace(b"51e5746406000000", b"51e5746407000000", 1)]:
        (out / "malformed.jxe").write_bytes(bad)
        _, err = run(out, [host, "link", "malformed.jxe", "malformed"], 1)
        require(b"invalid native" in err and not (out / "malformed").exists(), str(err))
    require(existing.read_bytes() == b"old", "overwrote an existing file")
    require(not list(out.glob(".jx*-*")), "leaked temporary file")
    print("Invalid bytecode, malformed native images and existing destinations rejected")

    # A changed compiler must actually change the behavior of its products.
    # A launcher replaying the original seed would fail this test.
    original = (out / DRIVER).read_text()
    anchor = 'lines.push("null")'
    require(original.count(anchor) == 1, "missing final return")
    injected = 'lines.push("text rebuilt")\n    lines.push("print 1")\n    '
    changed = original.replace(anchor, injected + anchor)
    (src / "changed.jx").write_text(changed)
    run(out, [stages[1], "compiler/changed.jx", "changed.jxb"])
    run(out, [host, "link", "changed.jxb", "changed"])
    run(out, [out / "changed", "examples/answer.jx", "changed-answer.jxb"])
    stdout, _ = run(out, [host, "run", "changed-answer.jxb"])
    require(stdout == b"JX 42\nrebuilt\n", f"changed backend ignored: {stdout!r}")
    mutated = native_build(out, host, [native[1]], "compiler/changed.jx", "mutated")
    changed = native_build(out, host, [out / "changed", *mutated], "examples/answer.jx", "rebuilt")
    for exe in changed:
        require(run(out, [exe]) == (stdout, b""), "native backend ignored change")
    print("Modified JX compiler changes the generated program")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path, help="new output directory")
    parser.add_argument("--native-only", action="store_true",
                        help="rebuild three native generations without rustc or jxb")
    args = parser.parse_args()
    bootstrap(args.seed.resolve(strict=True), args.out.resolve(), args.native_only)
