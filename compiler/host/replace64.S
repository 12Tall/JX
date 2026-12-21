// Standalone Linux x86-64 counterpart of src/formatter/save.rs.
// Inputs: ESI path, EDX expected, R9D replacement (native string handles).
// Returns EAX byte count and EDX status. EDI remains the write selector.
// Never write through the source fd. Pin the parent and source, stage a
// sibling, then compare both names and all source bytes before renameat.
.pushsection .rodata.jxc_replace,"a",@progbits
.balign 4
.global jxc_replace
.hidden jxc_replace
jxc_replace:
.long .Lreplace_end - .Lreplace_start

// All local calls leave RSP below the frame; RBP is its fixed base.
// struct stat on Linux x86-64 is 144 bytes.
.set TMP, 0                         // scratch for /proc path or temporary name
.set NAME, 40
.set STATUS, 48
.set ATTEMPT, 52
.set STAGEFD, 56
.set BEFORE, 64
.set STAGED, BEFORE+144
.set CHECK, STAGED+144
.set PATHBUF, CHECK+144
.set CHUNK, PATHBUF+{max_path}+1
.set FRAME, CHUNK+4096

.macro retry_nr nr
2:
    mov eax, \nr
    syscall
    cmp eax, -4
    je 2b
    test rax, rax
.endm

.Lreplace_start:
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    push rdi
    sub rsp, FRAME
    mov rbp, rsp
    mov r12d, edx
    mov r13d, r9d
    mov ebx, -1                     // source fd, first a pin, then O_RDWR
    mov r15d, -1                    // parent fd
    mov dword ptr [rbp+STAGEFD], -1
    mov dword ptr [rbp+STATUS], 2    // InvalidPath
    mov ecx, [rsi+4]
    test ecx, ecx
    jz .Lfinish
    cmp ecx, {max_path}
    ja .Lfinish
    add rsi, 8
    lea rdi, [rbp+PATHBUF]
    mov r14, rdi
.Lcopy_path:
    lodsb
    test al, al
    jz .Lfinish
    stosb
    cmp al, 47
    cmove r14, rdi
    dec ecx
    jne .Lcopy_path
    mov byte ptr [rdi], 0
    cmp r14, rdi
    je .Lfinish
    mov dword ptr [rbp+STATUS], 6    // TooLarge
    cmp dword ptr [r12+4], {max_limit}
    ja .Lfinish
    cmp dword ptr [r13+4], {max_limit}
    ja .Lfinish

    // Open the directory prefix (including the last slash) or ".".
    mov dword ptr [rbp+STATUS], 5    // IoError unless more specific
    lea rsi, [rbp+PATHBUF]
    lea rax, [rip+.Ldot]
    cmp r14, rsi
    cmove rsi, rax
    mov r8b, [r14]
    mov byte ptr [r14], 0
    mov edi, -100
    mov edx, 0x290000               // O_PATH | O_DIRECTORY | O_CLOEXEC
    retry_nr 257                    // openat
    mov [r14], r8b
    js .Lopen_error
    mov r15d, eax
    mov edi, r15d
    mov rsi, r14
    mov edx, 0x2a0000               // O_PATH | O_NOFOLLOW | O_CLOEXEC
    retry_nr 257
    js .Lopen_error
    mov ebx, eax
    mov edi, ebx
    lea rsi, [rbp+BEFORE]
    retry_nr 5                      // fstat
    js .Lfinish
    mov eax, [rbp+BEFORE+24]
    mov ecx, eax
    and ecx, 0xfe00                 // file type and special permission bits
    cmp ecx, 0x8000
    jne .Lunsafe_file
    cmp qword ptr [rbp+BEFORE+16], 1
    jne .Lunsafe_file
    test eax, 0x92                  // any write bit
    jz .Lreadonly
    mov eax, [r12+4]
    cmp [rbp+BEFORE+48], rax
    jne .Lstale

    // Reopen the pinned regular file for real read/write permission checks.
    // A name substitution must never turn the open into device or FIFO I/O.
    lea rsi, [rbp+TMP+39]
    mov byte ptr [rsi], 0
    mov eax, ebx
    call .Ldecimal
    sub rsi, 14
    mov rdi, rsi
    lea rsi, [rip+.Lproc]
    mov ecx, 14
    rep movsb
    lea rsi, [rdi-14]
    mov edi, -100
    mov edx, 0x80002                // O_RDWR | O_CLOEXEC
    retry_nr 257
    js .Lopen_error
    mov edi, ebx
    mov ebx, eax
    call .Lclose
    mov edi, ebx
    call .Lattributes
    jnz .Lattrs_error

    mov dword ptr [rbp+ATTEMPT], 0
.Lattempt:
    lea rsi, [rbp+TMP+39]
    mov byte ptr [rsi], 0
    mov eax, [rbp+ATTEMPT]
    call .Ldecimal
    dec rsi
    mov byte ptr [rsi], 45
    mov eax, 39                     // getpid
    syscall
    call .Ldecimal
    sub rsi, 8
    mov rax, 0x2d746d662d786a2e     // ".jx-fmt-"
    mov [rsi], rax
    mov [rbp+NAME], rsi
    mov edi, r15d
    mov edx, 0x800c1                // O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC
    mov r10d, 0x180                 // 0600
    retry_nr 257
    jns .Lcreated
    cmp eax, -17
    jne .Lopen_error
    inc dword ptr [rbp+ATTEMPT]
    cmp dword ptr [rbp+ATTEMPT], 128
    jb .Lattempt
    mov dword ptr [rbp+STATUS], 8
    jmp .Lfinish
.Lcreated:
    mov [rbp+STAGEFD], eax
    mov edi, eax
    call .Lattributes
    jnz .Lattrs_error
    mov edi, [rbp+STAGEFD]
    lea rsi, [rbp+STAGED]
    retry_nr 5
    js .Lfinish
    call .Lowner
    jne .Lowner_error

    mov edx, [r13+4]
    lea rsi, [r13+8]
    test edx, edx
    jz .Lmode
.Lwrite:
    retry_nr 1
    jle .Lfinish
    add rsi, rax
    sub edx, eax
    jne .Lwrite
.Lmode:
    mov esi, [rbp+BEFORE+24]
    and esi, 0x1ff
    retry_nr 91                     // fchmod
    js .Lfinish
    retry_nr 74                     // fsync
    js .Lfinish
    lea rsi, [rbp+STAGED]
    retry_nr 5
    js .Lfinish
    call .Lowner
    jne .Lowner_error
    cmp qword ptr [rbp+STAGED+16], 1
    jne .Lfinish
    mov eax, [rbp+BEFORE+24]
    cmp [rbp+STAGED+24], eax
    jne .Lfinish
    mov eax, [r13+4]
    cmp [rbp+STAGED+48], rax
    jne .Lfinish
    call .Lattributes
    jnz .Lattrs_error

    // Compare in bounded chunks, including an EOF check for appended bytes.
    mov r8d, [r12+4]
    lea r9, [r12+8]
.Lread:
    mov edi, ebx
    lea rsi, [rbp+CHUNK]
    mov edx, 4096
    retry_nr 0
    js .Lfinish
    jz .Leof
    sub r8d, eax
    jb .Lstale
    mov ecx, eax
    mov rdi, r9
    repe cmpsb
    jne .Lstale
    mov r9, rdi
    jmp .Lread
.Leof:
    test r8d, r8d
    jnz .Lstale
    mov edi, r15d
    mov rsi, [rbp+NAME]
    lea r8, [rbp+STAGED]
    call .Lverify
    jne .Lfinish
    mov edi, -100
    lea rsi, [rbp+PATHBUF]
    lea r8, [rbp+BEFORE]
    call .Lverify
    jne .Lstale
    mov edi, r15d
    mov rsi, r14
    lea r8, [rbp+BEFORE]
    call .Lverify
    jne .Lstale

    // Atomic publication. As in save.rs, Linux has no conditional rename
    // based on the destination inode after the last check.
    mov edi, r15d
    mov rsi, [rbp+NAME]
    mov edx, r15d
    mov r10, r14
    retry_nr 264                    // renameat
    js .Lfinish
    mov dword ptr [rbp+STATUS], 0
    jmp .Lfinish
.Lopen_error:
    cmp eax, -2
    je .Lmissing
    cmp eax, -20
    je .Lmissing
    cmp eax, -13
    je .Ldenied
    cmp eax, -1
    jne .Lfinish
.Ldenied:
    mov dword ptr [rbp+STATUS], 4
    jmp .Lfinish
.Lmissing:
    mov dword ptr [rbp+STATUS], 3
    jmp .Lfinish
.Lstale:
    mov dword ptr [rbp+STATUS], 16
    jmp .Lfinish
.Lunsafe_file:
    mov dword ptr [rbp+STATUS], 17
    jmp .Lfinish
.Lreadonly:
    mov dword ptr [rbp+STATUS], 18
    jmp .Lfinish
.Lattrs_error:
    mov dword ptr [rbp+STATUS], 19
    jmp .Lfinish
.Lowner_error:
    mov dword ptr [rbp+STATUS], 20
.Lfinish:
    mov edi, [rbp+STAGEFD]
    test edi, edi
    js .Lclose_source
    cmp dword ptr [rbp+STATUS], 0
    je .Lclose_stage
    // Only unlink a name still identifying our open temporary file.
    lea rsi, [rbp+STAGED]
    retry_nr 5
    js .Lclose_stage
    mov edi, r15d
    mov rsi, [rbp+NAME]
    lea r8, [rbp+STAGED]
    call .Lverify
    jne .Lclose_stage
    mov edi, r15d
    mov rsi, [rbp+NAME]
    xor edx, edx
    retry_nr 263                    // unlinkat
.Lclose_stage:
    mov edi, [rbp+STAGEFD]
    call .Lclose
.Lclose_source:
    mov edi, ebx
    call .Lclose
    mov edi, r15d
    call .Lclose
    mov edx, [rbp+STATUS]
    mov eax, [r13+4]
    add rsp, FRAME
    pop rdi
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret

.Lclose:
    test edi, edi
    js .Lclosed
    mov eax, 3                      // close is never retried
    syscall
.Lclosed:
    ret
.Lattributes:
    xor esi, esi
    xor edx, edx
    retry_nr 196                    // flistxattr(fd, NULL, 0)
    ret
.Lowner:
    mov rax, [rbp+BEFORE+28]        // uid and gid
    cmp [rbp+STAGED+28], rax
    ret
.Lverify:
    lea rdx, [rbp+CHECK]
    mov r10d, 0x100                 // AT_SYMLINK_NOFOLLOW
    retry_nr 262                    // newfstatat
    js .Lreplace_checked                    // negative return also means ZF=0
    mov rsi, r8
    mov rdi, rdx
    mov ecx, 36                     // device, inode, links, mode, uid, gid
    repe cmpsb
    jne .Lreplace_checked
    mov rax, [r8+48]                // size
    cmp [rdx+48], rax
    jne .Lreplace_checked
    lea rsi, [r8+88]                // mtime and ctime including nanoseconds
    lea rdi, [rdx+88]
    mov ecx, 4
    repe cmpsq
.Lreplace_checked:
    ret
.Ldecimal:
    mov ecx, 10
.Lreplace_digit:
    xor edx, edx
    div ecx
    add dl, 48
    dec rsi
    mov [rsi], dl
    test eax, eax
    jnz .Lreplace_digit
    ret
.Ldot:
    .asciz "."
.Lproc:
    .ascii "/proc/self/fd/"
.purgem retry_nr
.Lreplace_end:
.org jxc_replace+4096
.popsection
