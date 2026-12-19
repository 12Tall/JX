"""Build and verify three JX compiler generations, without modifying the seed."""
import argparse
import errno
import hashlib
import json
import os
from pathlib import Path
import resource
import shutil
import signal
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
DRIVER = "compiler/compile.jx"
MAX_TRANSPORT = 16 << 20
MAX_IMAGE_BYTES = (MAX_TRANSPORT - len(b"JXE1\n\n")) // 2
SAMPLES = ("answer", "scalar", "scalar_loop", "scalar_bits", "recursion",
           "control_flow", "loop", "tail", "inference", "operators", "ordering", "lexer", "json",
           "iteration", "modules/unpack", "bench/routes", "methods", "bench/inventory", "modules/users",
           "inheritance", "bench/tariffs", "interfaces", "bench/meters", "cleanup", "bench/cleanup",
           "composition", "bench/fleet", "closures", "generic_stack", "collections", "vector", "read_text")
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
CHECK_ERRORS = {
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
    "closure-interface": ("const f=fn Missing(n)=>n", "single 'call' method"),
    "closure-arg": (STEP + "const f=fn Step(n:bool)=>1", "interface signature mismatch"),
    "closure-result": (STEP + "const f=fn Step(n)=>false", "interface signature mismatch"),
    "closure-missing": (STEP + "const f=fn Step(n){if n>0 {return n}}", "interface signature mismatch"),
    "closure-default": (STEP + "fn f(x:Step=fn Step(n)=>n)=>x(1)", "closures are not supported in parameter defaults"),
    "closure-shadow": (STEP + "fn bad():Step {const k=1;return fn Step(n){k=n;return k}}", "cannot assign to const 'k'"),
    "closure-pattern": (STEP + "fn bad():Step {let [k]=[1];return fn Step(n)=>n+k}", "destructured bindings cannot be captured"),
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
}
ERRORS = {
    **CLASS_ERRORS,
    **CHECK_ERRORS,
    "try-missing": ("try {print(1)}", "expected 'catch'"),
    "catch-missing": ("try {} catch () {}", "expected identifier"),
    "catch-body": ("try {} catch (err) print(err)", "expected '{'"),
    "catch-receiver": ("try {} catch (this) {}", "invalid catch binding"),
    "catch-duplicate": ("try {} catch (e) {let e=1}", "'e' is already defined"),
    "catch-write": ("try {} catch (e) {e=1}", "cannot assign to 'e'"),
    "catch-leak": ("try {} catch (err) {}\nprint(err)", "unknown name 'err'"),
    "try-leak": ("try {const data=1} catch (e) {print(data)}", "unknown name 'data'"),
    "throw-empty": ("throw;", "throw needs an expression on the same line"),
    "throw-line": ("throw\n'late'", "throw needs an expression on the same line"),
    "catch-return": ("fn f():i32 {try {return 1} catch(e) {print(e)}}", "typed function must return on all paths"),
    "try-proof": ("import {readText} from \"std.fs\"\nconst x,e=readText(\"x\",10)\ntry {if e!=null {throw e}} catch(err) {print(err)}\nprint(x)", "unchecked result 'x'"),
    "method-repeat": ("class C { f(a)=>a }\nC().f(a:1,a:2)", "duplicate argument 'a'"),
    "pattern-duplicate": ("fn f([a], {x:a})=>a", "duplicate parameter 'a'"),
    "pattern-arg": ("fn f([x], x)=>x", "duplicate parameter 'x'"),
    "pattern-default": ("fn f([x]=[1])=>x", "destructured parameters must be required"),
    "pattern-class": ("class C([a])", "expected identifier"),
    "pattern-local": ("fn f([x]) {let x=1}", "'x' is already defined"),
    "pattern-index": ("for {x:y},y in [] {}", "'y' is already defined"),
    "pattern-loop": ("for [x] in [] {let x=1}", "'x' is already defined"),
    "pattern-const": ("const [x]=[1];[x]=[2]", "cannot assign to 'x'"),
    "pattern-leak": ("for [x] in [[1]] {} print(x)", "unknown name 'x'"),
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
    "parse-arity": ("print(JSON.parse())", "wrong argument count"),
    "parse-alias": ('import {parse as read} from "std.json"\nread(1,2)', "wrong argument count"),
    "json-arity": ("print(JSON.stringify())", "wrong argument count"),
    "json-alias": ('import {stringify as enc} from "std.json"\nenc(1,2)', "wrong argument count"),
    "has-arity": ("print(JSON.has({}))", "wrong argument count"),
    "frozen": ("const x=1; ({x}={x:2})", "cannot assign to 'x'"),
    "removed": ("print(undefined)", "'undefined' was removed, use null"),
    "syntax": ("fn broken() {", "expected '}'"),
    "unicode": ("const 名 = 1\r\nprint(1__2)", "2:8: numeric separator"),
    "digit": ("const n = 0b102", "invalid digit '2'"),
    "name": ("print(noSuchName)", "unknown name 'noSuchName'"),
    "const": ("const a = 1\na++", "cannot assign to 'a'"),
    "type": ("const x: Missing = 1", "unknown type 'Missing'"),
    "arity": ("fn f(x) => x\nf()", "wrong argument count"),
    "scope": ("if true { const x = 1 }\nprint(x)", "unknown name 'x'"),
    "private": ('import {hidden} from "./fixture"', "does not export hidden"),
    "absent": ('import {bad} from "./missing"', "missing.jx: NotFound"),
    "cycle": ('import {bad} from "./dir/../cycle"', "cyclic import"),
    "unsupported": ('import {chart} from "std.tui"', "unsupported import"),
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


def run(cwd, args, status=0, *, address_mib=None):
    def bound_address_space():
        limit = address_mib << 20
        resource.setrlimit(resource.RLIMIT_AS, (limit, limit))

    # Only rustc, invoked separately before bootstrapping, inherits PATH.
    result = subprocess.run(args, cwd=cwd, env={}, stdin=subprocess.DEVNULL,
                            preexec_fn=bound_address_space if address_mib else None,
                            capture_output=True, timeout=120)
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
        require(run(out, [*driver, DRIVER, obj, "--native"]) == (b"", b""), "native rebuild")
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


def pattern_order(seed, out, host, stages):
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
        ("field", "class A(x)\nclass B(y)\nprint(B(1).x)", b"missing or uninitialized field"),
        ("fixedfield", "class A(x)\nconst obj={}\nA(1).newKey=1", b"missing or uninitialized field"),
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
         b"native stack limit"),
        ("early", "fn f() => x\nprint(f())\nconst x = 42", b"uninitialized global"),
        ("below", "print([1][-1])", b"index out of bounds"),
        ("above", "const xs = [1]\nxs[1] = 2", b"index out of bounds"),
        ("pop", "const xs: i32[] = []\nprint(xs.pop())", b"pop from empty array"),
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
    # JXB resolves fields at run time. Native can already reject a field
    # or method that no shape in this program exposes.
    for name, access, reason in [
        ("storage", "Stack<i32>()._items", b"_items"),
        ("helper", "Map<i32,string>()._find(1)", b"_find"),
    ]:
        path = f"private-{name}.jx"
        (out / path).write_text(COLLECTION_IMPORT + f"print({access})")
        obj = out / f"private-{name}.jxb"
        run(out, [stages[0], path, obj])
        stdout, stderr = run(out, [host, "run", obj], 1)
        require(not stdout and reason in stderr, f"{access}: {stderr!r}")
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
        require(run(out, [*driver, DRIVER, image]) == (b"", b""), "unexpected compiler output")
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
        ("index", "print([1][1])", b"invalid index"),
        ("badarg", "fn f(x:i32)=>x\nprint(f('a'))", b"expected i32"),
        ("badret", "fn f():bool=>1\nprint(f())", b"expected bool"),
        ("badpattern", "const {length}=[1]", b"object destructuring requires an object"),
        ("badfield", "class A(x)\nconst obj={}\nA(1).newKey=1", b"missing field"),
    ]:
        path = f"{name}.jx"
        (out / path).write_text(source)
        errors = [run(out, [host, "run", obj], 1) for obj in build(path, name)]
        require(len(set(errors)) == 1 and reason in errors[0][1], name)

    print("6 matching JXB1 runtime errors checked")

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
