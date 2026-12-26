# Win64 ABI test for the bounded Flow UxTheme geometry API.
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
.macro open dpi, class=classes, hwnd=0
    mov $\hwnd,%ecx
    lea \class(%rip),%rdx
    mov $\dpi,%r8d
    extcall 0x3200
.endm
.macro close reg
    mov \reg,%rcx
    extcall 0x3208
.endm
.set case_no, 150
.macro hit x, y, options, expect, result=0, part=1, state=1, region=0, dc=0, rect=rectdata, output=4
    .set case_no,case_no+1
    mov $case_no,%ebp
    mov %r12,%rcx
    mov $\dc,%edx
    mov $\part,%r8d
    mov $\state,%r9d
    movq $\options,0x20(%rsp)
    lea \rect(%rip),%rax
    mov %rax,0x28(%rsp)
    movq $\region,0x30(%rsp)
    movabs $(((\y)&0xffffffff)<<32|((\x)&0xffffffff)),%rax
    mov %rax,0x38(%rsp)
    lea \output(%r13),%rax
    mov %rax,0x40(%rsp)
    movl $0xfacebeef,4(%r13)
    extcall 0x3210
    cmp $\result,%eax
    jne bad_hit
    cmpl $(0xface0000|\expect),4(%r13)
    jne bad_hit
    cmpl $0xfeedface,0(%r13)
    jne bad_hit
    cmpl $0xdeadbeef,8(%r13)
    jne bad_hit
.endm
_start:
    sub $0x128,%rsp
    movabs $0x500000004000,%r13
    movl $0xfeedface,0(%r13)
    movl $0xdeadbeef,8(%r13)
    # Static import and all dynamic identities agree; pinned PEB name.
    lea dll(%rip),%rcx
    extcall 0x3198
    test %rax,%rax
    mov $101,%ebp
    jz bad_dynamic
    mov %rax,%r14
    lea dll(%rip),%rcx
    extcall 0x31b8
    cmp %r14,%rax
    mov $102,%ebp
    jne bad_dynamic
    mov %r14,%rcx
    lea open_symbol(%rip),%rdx
    extcall 0x31a0
    movabs $0x500000003200,%rdx
    cmp (%rdx),%rax
    mov $103,%ebp
    jne bad_dynamic
    mov %r14,%rcx
    lea close_symbol(%rip),%rdx
    extcall 0x31a0
    movabs $0x500000003208,%rdx
    cmp (%rdx),%rax
    mov $104,%ebp
    jne bad_dynamic
    mov %r14,%rcx
    lea hit_symbol(%rip),%rdx
    extcall 0x31a0
    movabs $0x500000003210,%rdx
    cmp (%rdx),%rax
    mov $105,%ebp
    jne bad_dynamic
    mov %r14,%rcx
    lea absent(%rip),%rdx
    extcall 0x31a0
    test %rax,%rax
    mov $106,%ebp
    jnz bad_dynamic
    extcall 0x31b0
    cmp $127,%eax
    mov $107,%ebp
    jne bad_dynamic
    mov %gs:0x60,%rax
    mov 0x18(%rax),%rax
    lea 0x10(%rax),%r15
    mov (%r15),%rbx
    mov $40,%ecx
find_module:
    cmp %r15,%rbx
    mov $108,%ebp
    je bad_dynamic
    cmp %r14,0x30(%rbx)
    je found_module
    mov (%rbx),%rbx
    loop find_module
    mov $109,%ebp
    jmp bad_dynamic
found_module:
    cmpw $22,0x58(%rbx)
    mov $110,%ebp
    jne bad_dynamic
    mov 0x60(%rbx),%rsi
    lea wide_name(%rip),%rdi
    mov $24,%ecx
    repe cmpsb
    mov $111,%ebp
    jne bad_dynamic
    mov %r14,%rcx
    extcall 0x31c0
    test %eax,%eax
    mov $112,%ebp
    jz bad_dynamic
    lea dll(%rip),%rcx
    extcall 0x3198
    cmp %r14,%rax
    mov $113,%ebp
    jne bad_dynamic

    open 120
    test %rax,%rax
    jnz bad_open
    extcall 0x31b0
    cmp $87,%eax
    jne bad_open
    open 96,unknown_class
    test %rax,%rax
    jnz bad_open
    extcall 0x31b0
    cmp $50,%eax
    jne bad_open
    xor %ecx,%ecx
    xor %edx,%edx
    mov $96,%r8d
    extcall 0x3200
    test %rax,%rax
    jnz bad_open
    extcall 0x31b0
    cmp $998,%eax
    jne bad_open
    open 96,classes,0xdead
    test %rax,%rax
    jnz bad_open
    extcall 0x31b0
    cmp $1400,%eax
    jne bad_open

    # Real HWND returned by existing RegisterClassA/CreateWindowExA.
    # WNDCLASSA is 72 bytes; zero-initialized, stack scratch separate.
    lea wndproc(%rip),%rax
    mov %rax,40(%r13)
    lea class_name(%rip),%rax
    mov %rax,96(%r13)
    lea 32(%r13),%rcx
    extcall 0x3240
    test %eax,%eax
    jz bad_open
    xor %ecx,%ecx
    lea class_name(%rip),%rdx
    lea title(%rip),%r8
    mov $0x00cf0000,%r9d
    movq $100,0x20(%rsp)
    movq $100,0x28(%rsp)
    movq $400,0x30(%rsp)
    movq $300,0x38(%rsp)
    movq $0,0x40(%rsp)
    movq $0,0x48(%rsp)
    movq $0,0x50(%rsp)
    movq $0,0x58(%rsp)
    extcall 0x3248
    test %rax,%rax
    jz bad_open
    mov %rax,%r15
    mov %r15,%rcx
    lea classes(%rip),%rdx
    extcall 0x3218               # normal OpenThemeData
    test %rax,%rax
    jz bad_open
    mov %rax,%r12

    # Negative coordinate signs, exclusive bounds, every edge/corner.
    mov $0x1234,%ecx
    extcall 0x31a8
    hit 30,20,0,1
    extcall 0x31b0
    cmp $0x1234,%eax
    jne bad_hit
    hit -20,-10,0,13
    hit 99,-10,0,14
    hit -20,69,0,16
    hit 99,69,0,17
    hit -20,20,0,10
    hit 99,20,0,11
    hit 30,-10,0,12
    hit 30,69,0,15
    hit -21,20,0,0
    hit 100,20,0,0
    hit 30,70,0,0
    hit 30,-11,0,0
    hit -13,20,0,10
    hit -12,20,0,1             # exactly eight pixels from left
    hit -20,20,2,18
    hit 30,20,2,1
    hit 30,-10,4,2
    hit -20,-10,4,2
    hit -20,-10,0xf0,13
    hit 99,69,0x2f0,17
    hit -20,-10,0x10,10        # requested left zone only
    hit -20,-10,0x20,12        # requested top zone only
    hit -20,20,0x20,18         # border, but not a requested resizing zone
    hit 30,-10,0x14,2          # top caption, only left resizes
    hit 99,69,0xf0,17,0,1,3    # disabled caption state has same geometry
    hit 0,0,0,1,0,1,2,0,0,widerek
    hit 0,0,0,1,0,1,1,0,0,tinyrect

    # Errors preserve the entire output/canaries; unsupported part/state,
    # region, flags/template, invalid HDC and invalid rect.
    hit 30,20,0,0xbeef,0x80004001,2
    hit 30,20,0,0xbeef,0x80004001,1,7
    hit 30,20,0x100,0xbeef,0x80004001
    hit 30,20,0,0xbeef,0x80004001,1,1,33
    hit 30,20,0,0xbeef,0x80070006,1,1,0,77
    hit 30,20,6,0xbeef,0x80070057
    hit 30,20,0x200,0xbeef,0x80070057
    hit 30,20,0,0xbeef,0x80070057,1,1,0,0,badrect
    hit 30,20,0,0xbeef,0x80004003,1,1,0,0,rectdata,511
    # Read-only output and bad/NULL rectangle pointer.
    mov %r12,%rcx
    xor %edx,%edx
    mov $1,%r8d
    mov $1,%r9d
    movq $0,0x20(%rsp)
    lea rectdata(%rip),%rax
    mov %rax,0x28(%rsp)
    movq $0,0x30(%rsp)
    movq $0,0x38(%rsp)
    lea readonly(%rip),%rax
    mov %rax,0x40(%rsp)
    extcall 0x3210
    cmp $0x80004003,%eax
    jne bad_hit
    cmpl $0x1234abcd,readonly(%rip)
    jne bad_hit
    mov %r12,%rcx
    xor %edx,%edx
    mov $1,%r8d
    mov $1,%r9d
    movq $0,0x28(%rsp)
    lea 4(%r13),%rax
    mov %rax,0x40(%rsp)
    extcall 0x3210
    cmp $0x80004003,%eax
    jne bad_hit

    close %r12
    test %eax,%eax
    jnz bad_close
    close %r12
    cmp $0x80070006,%eax
    jne bad_close
    hit 0,0,0,0xbeef,0x80070006
    close %r15                # HWND is not a theme handle
    cmp $0x80070006,%eax
    jne bad_close
    # Closing after window destruction is supported; free its HWND.
    mov %r15,%rcx
    extcall 0x3250
    test %eax,%eax
    jz bad_close
    mov %r15,%rcx
    lea classes(%rip),%rdx
    mov $96,%r8d
    extcall 0x3200
    test %rax,%rax
    jnz bad_close
    # All eight real resource slots, exhaustion without fabricated handles,
    # and unique reuse of released slots with stale handles still rejected.
    xor %ebx,%ebx
open_slots:
    open 96
    test %rax,%rax
    jz bad_slots
    cmp %r12,%rax
    je bad_slots
    mov %rax,128(%r13,%rbx,8)
    inc %ebx
    cmp $8,%ebx
    jb open_slots
    open 96
    test %rax,%rax
    jnz bad_slots
    extcall 0x31b0
    cmp $8,%eax
    jne bad_slots
    xor %ebx,%ebx
close_slots:
    mov 128(%r13,%rbx,8),%rcx
    extcall 0x3208
    test %eax,%eax
    jnz bad_slots
    inc %ebx
    cmp $8,%ebx
    jb close_slots
    open 96
    test %rax,%rax
    jz bad_slots
    cmp 128(%r13),%rax
    je bad_slots
    mov %rax,%r12
    mov 128(%r13),%rcx
    extcall 0x3208
    cmp $0x80070006,%eax
    jne bad_slots
    hit 30,20,0,1
    close %r12
    test %eax,%eax
    jnz bad_slots

    mov $-11,%ecx
    extcall 0x3188
    mov %rax,%rcx
    lea receipt(%rip),%rdx
    mov $(receipt_end-receipt),%r8d
    lea 200(%r13),%r9
    movq $0,0x20(%rsp)
    extcall 0x3190
    test %eax,%eax
    jz bad_slots
    mov $37,%ecx
    jmp done
bad_dynamic:
    mov %ebp,%ecx
    jmp done
bad_open:
    mov $2,%ecx
    jmp done
bad_hit:
    mov %ebp,%ecx
    jmp done
bad_close:
    mov $4,%ecx
    jmp done
bad_slots:
    mov $5,%ecx
done:
    extcall 0x3180
    ud2
wndproc:
    xor %eax,%eax
    ret
dll: .asciz "UxThEmE.DlL"
open_symbol: .asciz "OpenThemeDataForDpi"
close_symbol: .asciz "CloseThemeData"
hit_symbol: .asciz "HitTestThemeBackground"
absent: .asciz "NoSuchThemeExport"
wide_name: .short 85,88,84,72,69,77,69,46,68,76,76,0
classes: .short 85,110,107,110,111,119,110,59,119,73,110,68,111,87,0
unknown_class: .short 85,110,107,110,111,119,110,0
class_name: .asciz "ThemeTestWindow"
title: .asciz "Theme test"
rectdata: .long -20,-10,100,70
badrect: .long 10,10,0,0
widerek: .long -2147483648,-2147483648,2147483647,2147483647
tinyrect: .long 0,0,1,1
readonly: .long 0x1234abcd
receipt: .ascii "UxTheme: static/dynamic, window geometry, lifetime, bounds passed"
receipt_end:
