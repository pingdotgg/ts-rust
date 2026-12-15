; The 128-bit helpers of compiler-rt, for the multivalue ABI of build.sh.
;
; LLVM calls these for u128 math. The ones of compiler_builtins give the
; result through memory, as Rust's C ABI does. With the multivalue ABI LLVM
; expects two wasm results, which a plain `ret i128` gives. build.sh links
; with --fatal-warnings, so a helper that is missing here is a link error
; ("signature mismatch"), not a wrong call.
;
; Rust cannot write these: it gives a u128 result through memory. They use
; no i128 math of their own, except the join of two halves.
target datalayout = "e-m:e-p:32:32-p10:8:8-p20:8:8-i64:64-i128:128-n32:64-S128-ni:1:10:20"
target triple = "wasm32-unknown-wasip1"

define i128 @__lshrti3(i128 %a, i32 %s) minsize optsize nounwind {
  %lo = trunc i128 %a to i64
  %h = lshr i128 %a, 64
  %hi = trunc i128 %h to i64
  %s64 = zext i32 %s to i64
  %big = icmp uge i32 %s, 64
  br i1 %big, label %b, label %c
b:
  %sb = sub i64 %s64, 64
  %r1 = lshr i64 %hi, %sb
  %e1 = zext i64 %r1 to i128
  ret i128 %e1
c:
  %z = icmp eq i32 %s, 0
  br i1 %z, label %zz, label %n
zz:
  ret i128 %a
n:
  %inv = sub i64 64, %s64
  %l1 = lshr i64 %lo, %s64
  %l2 = shl i64 %hi, %inv
  %l = or i64 %l1, %l2
  %hh = lshr i64 %hi, %s64
  %x1 = zext i64 %l to i128
  %x2 = zext i64 %hh to i128
  %x3 = shl i128 %x2, 64
  %x4 = or i128 %x3, %x1
  ret i128 %x4
}
define i128 @__ashlti3(i128 %a, i32 %s) minsize optsize nounwind {
  %lo = trunc i128 %a to i64
  %h = lshr i128 %a, 64
  %hi = trunc i128 %h to i64
  %s64 = zext i32 %s to i64
  %big = icmp uge i32 %s, 64
  br i1 %big, label %b, label %c
b:
  %sb = sub i64 %s64, 64
  %r1 = shl i64 %lo, %sb
  %e1 = zext i64 %r1 to i128
  %e2 = shl i128 %e1, 64
  ret i128 %e2
c:
  %z = icmp eq i32 %s, 0
  br i1 %z, label %zz, label %n
zz:
  ret i128 %a
n:
  %inv = sub i64 64, %s64
  %l1 = shl i64 %hi, %s64
  %l2 = lshr i64 %lo, %inv
  %hh = or i64 %l1, %l2
  %l = shl i64 %lo, %s64
  %x1 = zext i64 %l to i128
  %x2 = zext i64 %hh to i128
  %x3 = shl i128 %x2, 64
  %x4 = or i128 %x3, %x1
  ret i128 %x4
}
define i128 @__multi3(i128 %a, i128 %b) minsize optsize nounwind {
  %al = trunc i128 %a to i64
  %ah1 = lshr i128 %a, 64
  %ah = trunc i128 %ah1 to i64
  %bl = trunc i128 %b to i64
  %bh1 = lshr i128 %b, 64
  %bh = trunc i128 %bh1 to i64
  %m = and i64 %al, 4294967295
  %al1 = lshr i64 %al, 32
  %n = and i64 %bl, 4294967295
  %bl1 = lshr i64 %bl, 32
  %p0 = mul i64 %m, %n
  %p1 = mul i64 %al1, %n
  %p2 = mul i64 %m, %bl1
  %p3 = mul i64 %al1, %bl1
  %c0 = lshr i64 %p0, 32
  %t1 = add i64 %p1, %c0
  %t1l = and i64 %t1, 4294967295
  %t1h = lshr i64 %t1, 32
  %t2 = add i64 %p2, %t1l
  %t2h = lshr i64 %t2, 32
  %t2s = shl i64 %t2, 32
  %p0l = and i64 %p0, 4294967295
  %lo = or i64 %t2s, %p0l
  %h1 = add i64 %p3, %t1h
  %h2 = add i64 %h1, %t2h
  %q1 = mul i64 %al, %bh
  %q2 = mul i64 %ah, %bl
  %h3 = add i64 %h2, %q1
  %h4 = add i64 %h3, %q2
  %x1 = zext i64 %lo to i128
  %x2 = zext i64 %h4 to i128
  %x3 = shl i128 %x2, 64
  %x4 = or i128 %x3, %x1
  ret i128 %x4
}

; libc's utimensat calls this. The module has no OS file system (feature
; `host-fs`), so no run gets here, and the linker drops both. Without this,
; the linker would take all of compiler_builtins for it, and with it a
; `fmod` that needs the default ABI.
define void @__muloti4(ptr %result, i64 %a0, i64 %a1, i64 %b0, i64 %b1, ptr %overflow) {
  unreachable
}
