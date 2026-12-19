; Linux SysV ABI. Only literal format strings ever reach dprintf.
target triple = "x86_64-unknown-linux-gnu"
declare i32 @dprintf(i32, ptr, ...)
declare i64 @write(i32, ptr, i64)
declare void @_exit(i32) noreturn
@integer = private constant [5 x i8] c"%lld\00"
@space = private constant i8 32
@newline = private constant i8 10
@yes = private constant [4 x i8] c"true"
@no = private constant [5 x i8] c"false"

define internal void @bytes(i32 %fd, ptr %start, i64 %len) {
entry:
  br label %loop
loop:
  %p = phi ptr [ %start, %entry ], [ %next, %advance ]
  %n = phi i64 [ %len, %entry ], [ %left, %advance ]
  %empty = icmp eq i64 %n, 0
  br i1 %empty, label %done, label %send
send:
  %written = call i64 @write(i32 %fd, ptr %p, i64 %n)
  %ok = icmp sgt i64 %written, 0
  br i1 %ok, label %advance, label %fail
advance:
  %next = getelementptr i8, ptr %p, i64 %written
  %left = sub i64 %n, %written
  br label %loop
fail:
  call void @_exit(i32 1)
  unreachable
done:
  ret void
}

define internal void @print_int(i64 %x) {
  %n = call i32 (i32, ptr, ...) @dprintf(i32 1, ptr @integer, i64 %x)
  %ok = icmp sgt i32 %n, 0
  br i1 %ok, label %done, label %fail
fail:
  call void @_exit(i32 1)
  unreachable
done:
  ret void
}

define internal void @print_bool(i1 %x) {
  %p = select i1 %x, ptr @yes, ptr @no
  %len = select i1 %x, i64 4, i64 5
  call void @bytes(i32 1, ptr %p, i64 %len)
  ret void
}

define internal void @print_text(ptr %s) {
  %len = load i64, ptr %s
  %p = getelementptr i8, ptr %s, i64 8
  call void @bytes(i32 1, ptr %p, i64 %len)
  ret void
}
