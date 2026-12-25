# Windows x64 guest for the QEMU WaitOnAddress regression.
# Uses the real API-set import table built by pe_address_wait_qemu.py.
# Exit 37 means all documented checks passed; exit 2 means a check failed.
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
.macro pptr loc,regbyte
.if \regbyte == 1
    .byte 0x48,0x8d,0x0d
.else
    .byte 0x48,0x8d,0x15
.endif
    .long \loc-(0x1000+(. - _start)+4)
.endm
.macro getd loc
    .byte 0x8b,0x05
    .long \loc-(0x1000+(. - _start)+4)
.endm
.macro putd loc,val
    .byte 0xc7,0x05
    .long \loc-(0x1000+(. - _start)+8)
    .long \val
.endm
.macro incd loc
    .byte 0xf0,0xff,0x05
    .long \loc-(0x1000+(. - _start)+4)
.endm
.macro startthread
    xor %ecx,%ecx
    xor %edx,%edx
    lea worker(%rip),%r8
    xor %r9d,%r9d
    movq $0,32(%rsp)
    movq $0,40(%rsp)
    extcall 0x2188
    test %rax,%rax
    jz fail
.endm
.macro waiter size,time,compare
    pptr 0x3000,1
    pptr \compare,2
    mov $\size,%r8d
    mov $\time,%r9d
    extcall 0x2200
.endm
_start:
    sub $56,%rsp
    waiter 4,0,0x3004
    cmp $1,%eax
    jne fail
    waiter 4,25,0x3008
    test %eax,%eax
    jne fail
    extcall 0x21a0
    cmp $1460,%eax
    jne fail
    waiter 3,0,0x3008
    test %eax,%eax
    jne fail
    extcall 0x21a0
    cmp $87,%eax
    jne fail
    xor %ecx,%ecx
    pptr 0x3008,2
    mov $4,%r8d
    xor %r9d,%r9d
    extcall 0x2200
    test %eax,%eax
    jne fail
    extcall 0x21a0
    cmp $998,%eax
    jne fail
    startthread
    mov %rax,%r12
    mov $200,%ecx
    extcall 0x2198
    startthread
    mov %rax,%r13
    mov $200,%ecx
    extcall 0x2198
    getd 0x300c
    cmp $2,%eax
    jne fail
    putd 0x3000,1
    pptr 0x3000,1
    extcall 0x2208
    mov $200,%ecx
    extcall 0x2198
    getd 0x3010
    cmp $1,%eax
    jne fail
    mov %r12,%rcx
    xor %edx,%edx
    extcall 0x2190
    test %eax,%eax
    jne fail
    pptr 0x3000,1
    extcall 0x2210
    mov %r13,%rcx
    mov $5000,%edx
    extcall 0x2190
    test %eax,%eax
    jne fail
    getd 0x3010
    cmp $2,%eax
    jne fail
    mov $37,%ecx
    jmp finish
fail:
    mov $2,%ecx
finish:
    extcall 0x2180
    ud2
worker:
    sub $40,%rsp
    incd 0x300c
    waiter 4,5000,0x3008
    cmp $1,%eax
    jne endworker
    incd 0x3010
endworker:
    xor %eax,%eax
    add $40,%rsp
    ret
