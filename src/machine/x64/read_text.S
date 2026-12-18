// Linux x86-64, relocation-free. RSI = [byte count, scalar count, UTF-8],
// EDX = limit, RCX = status table, RAX = text allocator. Preserve the frame
// limit in R8. The allocator owns R12 (the free list) across this call.
.pushsection .rodata.jx_read_text,"a",@progbits
.balign 4
.global jx_read_text
.hidden jx_read_text
jx_read_text:
.long .Lfs_end - .Lfs_begin
.Lfs_begin:
    push rbx
    push rbp
    push r8
    push r13
    push r14
    push r15
    push rcx
    sub rsp, {max_path} + 1
    mov rbx, rax
    mov ebp, edx
    inc ebp                       // read at most limit + 1 bytes
    cmp edx, {max_limit}
    ja .Lfs_bad_limit             // includes negative limits
    mov ecx, [rsi]
    test ecx, ecx
    jz .Lfs_bad_path
    cmp ecx, {max_path}
    ja .Lfs_bad_path
    mov rdi, rsp
    add rsi, 8
    rep movsb
    mov byte ptr [rdi], 0
    mov rcx, rdi
    sub rcx, rsp
    mov rdi, rsp
    xor eax, eax
    repne scasb                   // reject any NUL before the terminator
    je .Lfs_bad_path

.Lfs_open:
    mov eax, 257                  // openat(AT_FDCWD, path, O_NONBLOCK|O_CLOEXEC)
    mov edi, -100
    mov rsi, rsp
    mov edx, 0x80800
    xor r10d, r10d
    syscall
    cmp eax, -4
    je .Lfs_open
    test rax, rax
    js .Lfs_open_error
    mov r14d, eax
.Lfs_stat:
    mov eax, 5                    // fstat(fd, reuse path buffer)
    mov edi, r14d
    mov rsi, rsp
    syscall
    cmp eax, -4
    je .Lfs_stat
    test eax, eax
    js .Lfs_close_error
    mov eax, [rsp + 24]
    and eax, 0xf000
    cmp eax, 0x8000               // S_IFREG
    jne .Lfs_close_error

    // Do not depend on st_size. Only touched pages need physical memory.
    mov eax, 9                    // mmap(NULL, limit+1, RW, PRIVATE|ANON, -1, 0)
    xor edi, edi
    mov esi, ebp
    mov edx, 3
    mov r10d, 0x22
    mov r8, -1
    xor r9d, r9d
    syscall
    cmp rax, -4095
    jae .Lfs_close_error
    mov r13, rax
    xor r15d, r15d
.Lfs_read:
    xor eax, eax
    mov edi, r14d
    lea rsi, [r13 + r15]
    mov edx, ebp
    sub edx, r15d
    syscall
    cmp eax, -4
    je .Lfs_read
    test rax, rax
    js .Lfs_read_error
    jz .Lfs_close
    add r15d, eax
    cmp r15d, ebp
    jb .Lfs_read
    jmp .Lfs_close
.Lfs_read_error:
    mov r15d, -1
.Lfs_close:
    mov eax, 3                    // never retry close after EINTR
    mov edi, r14d
    syscall
    mov edx, 5                    // IoError
    test eax, eax
    js .Lfs_unmap
    test r15d, r15d
    js .Lfs_unmap
    mov edx, 6                    // TooLarge
    cmp r15d, ebp
    je .Lfs_unmap

    // Count scalars. Only the first continuation has lead-dependent bounds.
    // E0/F0 exclude overlong forms, ED surrogates, F4 values above U+10FFFF.
    mov rsi, r13
    lea rdi, [r13 + r15]
    xor edx, edx
.Lfs_next:
    cmp rsi, rdi
    je .Lfs_valid
    movzx eax, byte ptr [rsi]
    inc rsi
    inc edx
    cmp al, 0x80
    jb .Lfs_next
    cmp al, 0xc2
    jb .Lfs_invalid
    cmp al, 0xf4
    ja .Lfs_invalid
    mov ecx, 1
    cmp al, 0xe0
    jb .Lfs_bounds
    inc ecx
    cmp al, 0xf0
    jb .Lfs_bounds
    inc ecx
.Lfs_bounds:
    lea r9, [rsi + rcx]
    cmp r9, rdi
    ja .Lfs_invalid
    cmp al, 0xe0
    jne .Lfs_ed
    cmp byte ptr [rsi], 0xa0
    jb .Lfs_invalid
.Lfs_ed:
    cmp al, 0xed
    jne .Lfs_f0
    cmp byte ptr [rsi], 0xa0
    jae .Lfs_invalid
.Lfs_f0:
    cmp al, 0xf0
    jne .Lfs_f4
    cmp byte ptr [rsi], 0x90
    jb .Lfs_invalid
.Lfs_f4:
    cmp al, 0xf4
    jne .Lfs_cont
    cmp byte ptr [rsi], 0x90
    jae .Lfs_invalid
.Lfs_cont:
    mov al, [rsi]
    and al, 0xc0
    cmp al, 0x80
    jne .Lfs_invalid
    inc rsi
    dec ecx
    jnz .Lfs_cont
    jmp .Lfs_next
.Lfs_invalid:
    mov edx, 7                    // InvalidUtf8
    jmp .Lfs_unmap
.Lfs_valid:
    test edx, edx
    jz .Lfs_unmap                 // empty input uses the empty pool string
    mov ecx, r15d
    call rbx                      // alloc_text preserves ECX and EDX
    test eax, eax
    jz .Lfs_no_text
    mov [rax + 8], edx
    lea rdi, [rax + 12]
    mov rsi, r13
    rep movsb
    neg eax                       // transfer the new text to the caller
    xor edx, edx
    jmp .Lfs_release
.Lfs_no_text:
    mov edx, 5
.Lfs_unmap:
    xor eax, eax
.Lfs_release:
    mov r15d, eax
    mov eax, 11                   // munmap on every path after successful mmap
    mov rdi, r13
    mov esi, ebp
    syscall
    mov eax, r15d
    jmp .Lfs_return

.Lfs_close_error:
    mov eax, 3                    // fstat, type or mmap failure before read
    mov edi, r14d
    syscall
    mov edx, 5
    jmp .Lfs_error
.Lfs_open_error:
    mov edx, 3                    // NotFound
    cmp eax, -2
    je .Lfs_error
    cmp eax, -20
    je .Lfs_error
    mov edx, 4                    // PermissionDenied
    cmp eax, -13
    je .Lfs_error
    cmp eax, -1
    je .Lfs_error
    mov edx, 5
    jmp .Lfs_error
.Lfs_bad_limit:
    mov edx, 1                    // InvalidLimit
    jmp .Lfs_error
.Lfs_bad_path:
    mov edx, 2                    // InvalidPath
.Lfs_error:
    xor eax, eax
.Lfs_return:
    add rsp, {max_path} + 1
    pop rcx
    test eax, eax
    cmovz eax, [rcx]
    mov edx, [rcx + rdx*4]
    pop r15
    pop r14
    pop r13
    pop r8
    pop rbp
    pop rbx
    ret
.Lfs_end:
.org jx_read_text + 1024
.popsection
