"""Run the current-process Win32 handle queries in an offline x64 guest."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Win32 process: own PID, STILL_ACTIVE and handle checks passed'
SRC = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
_start:
    sub $40,%rsp
    movabs $0x500000003000,%r12
    extcall 0x2188                    # GetCurrentProcess
    mov %rax,%r13
    extcall 0x2190                    # GetCurrentProcessId
    mov %eax,%r14d
    test %eax,%eax
    jz bad_pid
    mov $5678,%ecx
    extcall 0x21a8                    # SetLastError
    mov %r13,%rcx
    extcall 0x2198                    # GetProcessId
    cmp %r14d,%eax
    jne bad_pid
    movl $0x1248feba,4(%r12)
    mov %r13,%rcx
    mov %r12,%rdx
    extcall 0x21a0                    # GetExitCodeProcess
    cmp $1,%eax
    jne bad_status
    cmpl $259,0(%r12)
    jne bad_status
    cmpl $0x1248feba,4(%r12)
    jne bad_status
    extcall 0x21b0                    # GetLastError
    cmp $5678,%eax
    jne bad_status
    xor %ecx,%ecx
    extcall 0x2198
    test %eax,%eax
    jne bad_args
    extcall 0x21b0
    cmp $6,%eax                      # ERROR_INVALID_HANDLE
    jne bad_args
    movl $12345,0(%r12)
    mov $-2,%rcx                     # current-thread pseudohandle isn't a process
    mov %r12,%rdx
    extcall 0x21a0
    test %eax,%eax
    jne bad_args
    extcall 0x21b0
    cmp $6,%eax
    jne bad_args
    cmpl $12345,0(%r12)
    jne bad_args
    mov %r13,%rcx
    lea readonly(%rip),%rdx
    extcall 0x21a0
    test %eax,%eax
    jne bad_args
    extcall 0x21b0
    cmp $998,%eax                    # ERROR_NOACCESS
    jne bad_args
    mov %r13,%rcx
    xor %edx,%edx
    extcall 0x21a0
    test %eax,%eax
    jne bad_args
    extcall 0x21b0
    cmp $998,%eax
    jne bad_args
    mov $-11,%ecx
    extcall 0x21b8                    # GetStdHandle(stdout)
    mov %rax,%rcx
    lea message(%rip),%rdx
    mov $(message_end-message),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    extcall 0x21c0                    # WriteConsoleA
    test %eax,%eax
    jz bad_report
    mov $37,%ecx
    jmp exit
bad_pid:    mov $11,%ecx; jmp exit
bad_status: mov $12,%ecx; jmp exit
bad_args:   mov $13,%ecx; jmp exit
bad_report: mov $14,%ecx
exit:
    extcall 0x2180                    # ExitProcess
    ud2
readonly: .long 0
message: .ascii "Win32 process: own PID, STILL_ACTIVE and handle checks passed"
message_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'PROCTEST', SRC,
        (b'ExitProcess', b'GetCurrentProcess', b'GetCurrentProcessId', b'GetProcessId',
         b'GetExitCodeProcess', b'SetLastError', b'GetLastError', b'GetStdHandle',
         b'WriteConsoleA'))


if __name__ == '__main__':
    run_fixture(fixture, 'proctest.exe', RECEIPT, __doc__)
