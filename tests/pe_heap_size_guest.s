# Windows x64 ABI fixture; assembled and linked by pe_heap_size_qemu.py.
# Two simultaneously running processes use the same heap virtual addresses,
# but allocations and reported sizes must remain independent.
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
.macro size base, flags, result
    mov %r12,%rcx
    mov $\flags,%edx
    mov \base,%r8
    extcall 0x2198
    cmp $\result,%rax
    jne fail
.endm
_start:
    sub $40,%rsp
    extcall 0x2188    # GetProcessHeap
    mov %rax,%r12
    test %rax,%rax
    jz fail
    # Even when another concurrent process has allocated its first block,
    # the same address is not allocated in this process yet.
    movabs $0x620000000000,%r13
    size %r13,0,-1
    mov %r12,%rcx
    xor %edx,%edx
.ifdef SECOND
    mov $17,%r8d
.else
    mov $513,%r8d
.endif
    extcall 0x2190    # HeapAlloc
    test %rax,%rax
    jz fail
    mov %rax,%r13
    mov $0x1234,%ecx
    extcall 0x21b0    # SetLastError
.ifdef SECOND
    size %r13,0,17
.else
    size %r13,0,513
    size %r13,1,513   # accepted flag, serialization retained
.endif
    extcall 0x21b8    # GetLastError; HeapSize does not set it
    cmp $0x1234,%eax
    jne fail
    lea 1(%r13),%r14
    size %r14,0,-1    # interior pointer
    xor %r14d,%r14d
    size %r14,0,-1    # NULL
    size %r13,8,-1    # invalid flag
    xor %ecx,%ecx     # invalid heap handle
    xor %edx,%edx
    mov %r13,%r8
    extcall 0x2198
    cmp $-1,%rax
    jne fail
    extcall 0x21b8
    cmp $0x1234,%eax
    jne fail
.ifndef SECOND
    # Mark that the first allocation is live; the harness starts B only now.
    mov $-11,%ecx
    extcall 0x21c8    # GetStdHandle(STD_OUTPUT_HANDLE)
    mov %rax,%rcx
    lea ready(%rip),%rdx
    mov $ready_end-ready,%r8d
    movabs $0x500000003000,%r9
    movq $0,32(%rsp)
    extcall 0x21d0    # WriteConsoleA
    test %rax,%rax
    jz fail
    # Wait while the second process independently allocates/queries.
    mov $30000,%ecx
    extcall 0x21c0
    size %r13,0,513
.endif
    mov %r12,%rcx
    xor %edx,%edx
    mov %r13,%r8
    extcall 0x21a0    # HeapFree
    cmp $1,%rax
    jne fail
    size %r13,0,-1    # freed pointer cannot disclose size
    mov %r12,%rcx
    xor %edx,%edx
    mov $257,%r8d
    extcall 0x2190
    test %rax,%rax
    jz fail
    mov %rax,%r13
    size %r13,0,257   # re-allocation, updated logical size
    mov %r12,%rcx
    xor %edx,%edx
    mov %r13,%r8
    extcall 0x21a0
    test %rax,%rax
    jz fail
    mov $37,%ecx
    jmp finish
fail:
    mov $2,%ecx
finish:
    extcall 0x2180
    ud2

ready:
    .ascii "HEAPA allocation live\n"
ready_end:
