# Win32 thread wake boost

`SetThreadPriorityBoost` disables temporary wake boosts when its second argument is nonzero. Passing zero enables boosting again. `GetThreadPriorityBoost` writes the disable state as a 32-bit `BOOL`. Both APIs accept the current-thread pseudo-handle and open same-process `CreateThread` handles. Closing a handle does not change the thread's setting; a newly installed thread starts enabled. Invalid handles and inaccessible query buffers fail.

A pending single- or multiple-object wait that acquires its target can earn one extra PIT slice before normal round-robin scheduling resumes. An immediate acquisition, a timeout, a plain sleep, or a voluntary yield does not create a boost. A thread that yields forfeits any pending extra slice. Wake boosts do not set base priorities, weight process classes, or delay another runnable entry by more than one slice per boosted thread's turn. This is Flow scheduling, not the Windows scheduler's policy for all wake sources. In particular, address wakes and APC-only completions do not take this path.

The offline `tests/pe_priority_boost_qemu.py` fixture checks disabled and enabled dispatch against a runnable sibling, confirms the sibling still runs, and checks independent settings and invalid parameters in ring 3.

[Microsoft SetThreadPriorityBoost reference](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-setthreadpriorityboost)
