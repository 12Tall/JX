// Linux x86-64, relocation-free. EDI selects the operation. RSI and RDX
// carry addresses of [byte count, scalar count, UTF-8] or an i32 in EDX.
// RCX = status table, RAX = text allocator, R10 = process state when used.
// Preserve the frame limit in R8. The allocator owns R12 (free list).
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
    cmp edi, 7
    jae .Lplatform
    cmp edi, 2
    je .Lfs_arg
    cmp edi, 3
    je .Lfs_join
    cmp edi, 4
    je .Lfs_create
    ja .Lfs_stream

    mov ebp, edx
    inc ebp                       // read at most limit + 1 bytes
    cmp edx, {max_limit}
    ja .Lfs_bad_limit             // includes negative limits
    mov r14d, -1                  // borrowed stdin (an owned file can be fd 0)
    test edi, edi
    jnz .Lfs_map
    call .Lfs_path
    jc .Lfs_bad_path
    mov rdi, rsp
    rep movsb
    mov byte ptr [rdi], 0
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

.Lfs_map:
    // Do not depend on st_size. Only touched pages need physical memory.
.if {jxc}
    // An entire limit+1 mapping can exhaust the compiler's address space
    // even for a tiny module. Reuse the path scratch after fstat. Keep
    // stdin's full reservation so a failed growth cannot consume input.
    mov [rsp], ebp
    test r14d, r14d
    js .Lfs_reserve
    mov eax, 65536
    cmp ebp, eax
    cmova ebp, eax
.Lfs_reserve:
.endif
    mov eax, 9                    // mmap(NULL, capacity, RW, PRIVATE|ANON, -1, 0)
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
    test edi, edi
    cmovs edi, eax                // syscall number for read is zero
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
.if {jxc}
    // A full chunk is not EOF. Double up to the original limit+1.
    // Only R13 points into this private buffer, so moving it is safe.
    cmp ebp, [rsp]
    jae .Lfs_close
    mov rdi, r13
    mov esi, ebp
    lea edx, [rbp+rbp]
    cmp edx, [rsp]
    cmova edx, [rsp]
    mov r10d, 1                   // MREMAP_MAYMOVE
    mov eax, 25
    syscall
    cmp rax, -4095
    jae .Lfs_read_error           // release the original mapping and fd
    mov r13, rax
    mov ebp, edx
    jmp .Lfs_read
.else
    jmp .Lfs_close
.endif
.Lfs_read_error:
    mov r15d, eax                 // -errno
.Lfs_close:
    test r14d, r14d
    js .Lfs_stdin
    mov eax, 3                    // never retry close after EINTR
    mov edi, r14d
    syscall
    mov edx, 5                    // IoError
    test eax, eax
    js .Lfs_unmap
    jmp .Lfs_read_done
.Lfs_stdin:
    mov edx, 10                   // WouldBlock
    cmp r15d, -11
    je .Lfs_unmap
    mov edx, 5
.Lfs_read_done:
    test r15d, r15d
    js .Lfs_unmap
    mov edx, 6                    // TooLarge
    cmp r15d, ebp
    je .Lfs_unmap

    jmp .Lfs_decode

.Lfs_arg:
    // [initial rsp] is argc, followed by argv[0], argv[1], ...
    mov rsi, [r10]
    mov eax, edx
    inc rax
    mov edx, 9                    // ArgOutOfRange (also rejects negative indices)
    cmp rax, [rsi]
    jae .Lfs_error
    mov r13, [rsi + rax*8 + 8]
.Lfs_borrowed:
    xor ebp, ebp                  // argv and envp are borrowed; never munmap
    mov rdi, r13
    mov rcx, -1
    xor eax, eax
    repne scasb
    sub rdi, r13
    lea r15d, [rdi - 1]
.Lfs_decode:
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
    test ebp, ebp
    jz .Lfs_return
    mov r15d, eax
    mov eax, 11                   // munmap on every path after successful mmap
    mov rdi, r13
    mov esi, ebp
    syscall
    mov eax, r15d
    jmp .Lfs_return

.Lfs_close_error:
    test r14d, r14d
    js .Lfs_io_error
    mov eax, 3                    // fstat, type or mmap failure before read
    mov edi, r14d
    syscall
.Lfs_io_error:
    mov edx, 5
    jmp .Lfs_error
.Lfs_open_error:
    call .Lfs_file_status
    mov edx, ebx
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

// Validate an individual JX path. On success RSI points to its bytes
// and ECX is its length. The caller decides whether '/' is allowed.
.Lfs_path:
    mov ecx, [rsi]
    test ecx, ecx
    jz .Lfs_invalid_path
    cmp ecx, {max_path}
    ja .Lfs_invalid_path
    add rsi, 8
    mov rdi, rsi
    xor eax, eax
    repne scasb
    je .Lfs_invalid_path
    mov ecx, [rsi-8]
    clc
    ret
.Lfs_invalid_path:
    stc
    ret

.Lfs_join:
    call .Lfs_path
    jc .Lfs_bad_path
    mov r13, rsi
    mov ebp, ecx
    mov r15d, [rsi-4]             // scalar count
.Lfs_trim:
    test ebp, ebp
    jz .Lfs_part
    cmp byte ptr [r13+rbp-1], 47  // trim trailing '/'
    jne .Lfs_part
    dec ebp
    dec r15d
    jmp .Lfs_trim
.Lfs_part:
    mov rsi, rdx
    call .Lfs_path
    jc .Lfs_bad_path
    cmp byte ptr [rsi], 47
    je .Lfs_bad_path
    mov r14, rsi
    lea ecx, [rcx+rbp+1]
    cmp ecx, {max_path}
    ja .Lfs_bad_path
    call rbx
    test eax, eax
    jz .Lfs_io_error
    add r15d, [r14-4]
    inc r15d
    mov [rax+8], r15d
    lea rdi, [rax+12]
    mov rsi, r13
    mov ecx, ebp
    rep movsb
    mov byte ptr [rdi], 47
    inc rdi
    mov rsi, r14
    mov ecx, [rsi-8]
    rep movsb
    neg eax
    xor edx, edx
    jmp .Lfs_return

// Complete a write from R13 (text record) to EDI. Return zero, or
// -errno. Save the end of the last written prefix in RSI even on error.
.Lfs_write:
    lea rsi, [r13+8]
    mov edx, [r13]
    test edx, edx
    jz .Lfs_written
.Lfs_more:
    mov eax, 1                    // write
    syscall
    cmp eax, -4
    je .Lfs_more
    test rax, rax
    js .Lfs_write_done
    jz .Lfs_zero
    add rsi, rax
    sub edx, eax
    jnz .Lfs_more
.Lfs_written:
    xor eax, eax
.Lfs_write_done:
    ret
.Lfs_zero:
    mov eax, -5                   // EIO on zero progress
    ret

.Lfs_stream:
    mov edx, 6                    // TooLarge
    cmp dword ptr [rsi], {max_limit}
    ja .Lfs_error
    mov r13, rsi
    lea r14d, [rdi-4]             // 5 -> stdout, 6 -> stderr
    mov r15, r10
    // Ignore SIGPIPE to allow write() to report EPIPE to user code.
    mov qword ptr [rsp], 1
    mov qword ptr [rsp+8], 0
    mov qword ptr [rsp+16], 0
    mov qword ptr [rsp+24], 0
    mov eax, 13                   // rt_sigaction(SIGPIPE, &ignore, NULL, 8)
    mov edi, 13
    mov rsi, rsp
    xor edx, edx
    mov r10d, 8
    syscall
    test eax, eax
    js .Lfs_io_error
    mov edi, r14d
    call .Lfs_write
    cmp r14d, 2
    jne .Lfs_stream_status
    lea rcx, [r13+8]
    cmp rsi, rcx
    je .Lfs_stream_status
    cmp byte ptr [rsi-1], 10
    setne byte ptr [r15+12]        // JSON separator needed after partial line
.Lfs_stream_status:
    xor edx, edx
    test eax, eax
    jz .Lfs_error
    mov edx, 11                   // BrokenPipe
    cmp eax, -32
    je .Lfs_error
    mov edx, 10                   // WouldBlock
    cmp eax, -11
    je .Lfs_error
    jmp .Lfs_io_error

// Create only through a private temporary in one pinned parent directory.
// R13 = text, R14 = destination basename, R15D = parent fd, EBP = temporary
// fd. The caller's path buffer remains valid until after publication.
.Lfs_create:
    mov r13, rdx
    call .Lfs_path
    jc .Lfs_bad_path
    mov rdi, rsp
    rep movsb
    mov byte ptr [rdi], 0
    mov r14, rdi
.Lfs_basename:
    cmp r14, rsp
    je .Lfs_name
    cmp byte ptr [r14-1], 47
    je .Lfs_name
    dec r14
    jmp .Lfs_basename
.Lfs_name:
    cmp byte ptr [r14], 0
    je .Lfs_bad_path
    cmp word ptr [r14], 46
    je .Lfs_bad_path              // "."
    cmp word ptr [r14], 0x2e2e
    jne .Lfs_size
    cmp byte ptr [r14+2], 0
    je .Lfs_bad_path              // ".."
.Lfs_size:
    mov edx, 6
    cmp dword ptr [r13], {max_limit}
    ja .Lfs_error
    mov rsi, rsp
    cmp r14, rsi
    je .Lfs_cwd
    lea rax, [rsi+1]
    cmp r14, rax
    je .Lfs_root
    mov byte ptr [r14-1], 0
    jmp .Lfs_directory
.Lfs_cwd:
    lea rsi, [rip+.Lfs_dot]
    jmp .Lfs_directory
.Lfs_root:
    lea rsi, [rip+.Lfs_slash]
    jmp .Lfs_directory
.Lfs_dot:
    .asciz "."
.Lfs_slash:
    .asciz "/"
.Lfs_directory:
    mov eax, 257                  // openat(AT_FDCWD, parent, O_PATH|O_DIRECTORY|O_CLOEXEC)
    mov edi, -100
    mov edx, 0x290000
    xor r10d, r10d
    syscall
    cmp eax, -4
    je .Lfs_directory
    test eax, eax
    js .Lfs_open_error
    mov r15d, eax
    sub rsp, 32                   // name [0..23], saved pointer [24..31]
    mov byte ptr [rsp+23], 0
    xor ebx, ebx
.Lfs_attempt:
    // Generate .jx-<pid>-<attempt> backwards in the scratch buffer.
    lea rsi, [rsp+23]
    mov eax, ebx
    call .Lfs_number
    dec rsi
    mov byte ptr [rsi], 45
    mov eax, 39                   // getpid
    syscall
    call .Lfs_number
    sub rsi, 4
    mov dword ptr [rsi], 0x2d786a2e
    mov [rsp+24], rsi
    lea rcx, [rsp+24]
    sub rcx, rsi
    mov rdi, r14
    repe cmpsb                    // include terminator; never use destination
    je .Lfs_collision
.Lfs_exclusive:
    mov eax, 257                  // openat(dirfd, temporary, O_WRONLY|O_CREAT|O_EXCL|O_CLOEXEC, 0600)
    mov edi, r15d
    mov rsi, [rsp+24]
    mov edx, 0x800c1
    mov r10d, 0x180
    syscall
    cmp eax, -4
    je .Lfs_exclusive
    cmp eax, -17
    jne .Lfs_opened
.Lfs_collision:
    inc ebx
    cmp ebx, 64
    jb .Lfs_attempt
    mov ebx, 5
    jmp .Lfs_close_directory
.Lfs_opened:
    test eax, eax
    js .Lfs_create_failure
    mov ebp, eax
    mov edi, eax
    call .Lfs_write
    mov ebx, eax
    mov eax, 3                    // close once, even if write failed
    mov edi, ebp
    syscall
    or eax, ebx
    mov ebx, 5
    js .Lfs_unlink
.Lfs_publish:
    mov eax, 316                  // renameat2(..., RENAME_NOREPLACE)
    mov edi, r15d
    mov rsi, [rsp+24]
    mov edx, r15d
    mov r10, r14
    mov r8d, 1
    syscall
    cmp eax, -4
    je .Lfs_publish
    xor ebx, ebx
    test eax, eax
    jz .Lfs_close_directory
    mov ebx, 8                    // AlreadyExists
    cmp eax, -17
    je .Lfs_unlink
    call .Lfs_file_status
.Lfs_unlink:
    mov eax, 263                  // unlinkat: only after successful exclusive open
    mov edi, r15d
    mov rsi, [rsp+24]
    xor edx, edx
    syscall
    cmp eax, -4
    je .Lfs_unlink
    jmp .Lfs_close_directory
.Lfs_create_failure:
    call .Lfs_file_status
.Lfs_close_directory:
    add rsp, 32
    mov eax, 3
    mov edi, r15d
    syscall
    mov edx, ebx
    test edx, edx
    jnz .Lfs_error                // preserve primary error
    test eax, eax
    js .Lfs_io_error
    jmp .Lfs_error
.Lfs_file_status:
    mov ebx, 3                    // NotFound
    cmp eax, -2
    je .Lfs_status_done
    cmp eax, -20
    je .Lfs_status_done
    mov ebx, 4                    // PermissionDenied
    cmp eax, -13
    je .Lfs_status_done
    cmp eax, -1
    je .Lfs_status_done
    mov ebx, 5
.Lfs_status_done:
    ret
.Lfs_number:
    mov ecx, 10
.Lfs_digit:
    xor edx, edx
    div ecx
    add dl, 48
    dec rsi
    mov [rsi], dl
    test eax, eax
    jnz .Lfs_digit
    ret
