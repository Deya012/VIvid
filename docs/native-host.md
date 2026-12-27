# Native macOS host

This is the design and status of the host that runs VIctory on macOS with no Wine: a macOS process that maps the title's x86-64 PE image itself, binds its imports to `victory-hle`, and runs it. Today the title's code runs as x86-64 under Rosetta in an x86-64 macOS process. The ARM64 static recompiler will plug into the same host interfaces from an arm64 process, and the Metal backend will take over from D3D12 behind `victory-gpu`.

Wine-based work continues on the `test/run-C*` branches. This branch (`native/host-2`) only adds code beside it. On Windows and Wine the loader and runtime behave as before.

## macOS setup and launcher paths

`native-setup.sh` and `run-native.sh` use Cargo's resolved `target_directory`
from `cargo metadata --format-version 1 --no-deps --offline`. This honors
`CARGO_TARGET_DIR` and local/global `build.target-dir` configuration, including
paths with spaces (the setup finding in [#13](https://github.com/LakshanSivakumar/Native-Victory-macOS/issues/13)).
Both select `x86_64-apple-darwin/release/victory` within that directory. Use the
same Cargo configuration when building and launching; a one-off build with
`--target-dir` must be matched by configuration or an environment override when
launching. The launcher needs Cargo available and reports configuration errors
rather than falling back to a possibly stale default binary.

Both scripts also find rustup when it is installed but not on PATH yet: in
`$CARGO_HOME/bin` (default `~/.cargo/bin`), where the rustup.rs installer puts
it before a new terminal opens, and in `$HOMEBREW_PREFIX/opt/rustup/bin`, since
Homebrew's rustup formula is keg-only. Setup warns and uses it. The launcher
uses it only when no `cargo` is on PATH, and says so plainly when there is
neither.

Game-free regressions use real Cargo resolution and fixture executables under
stock macOS Bash 3.2: `/bin/bash tools/macos/tests/target-directory.sh`.
Setup prerequisites and its build are stubbed; no game or SDK files are needed.

## Status

| Piece | State |
|-------|-------|
| `victory-platform`: memory (reserve, commit, protect, query, page pools), threads, events, semaphores, wait-on-address | Done, with a Win32 and a macOS backend and the same conformance tests on both |
| Loader and thunks on the Wine path call `victory-platform` for memory | Done (`windows.rs`, `thunks.rs`, `tls.rs`) |
| `victory-loader::native`: map, relocate, protect, bind, TLS, TEB, calling-convention bridge, run | Done, x86-64 Rosetta host |
| `victory-hle::host_posix`: first kernel32 calls on POSIX | 24 functions; `VirtualAlloc` is 64 KiB granular |
| Probe PE end to end under Rosetta | Done |
| Exceptions: signal handler, vectored handlers, SEH over `.pdata`, `RaiseException` | Done (`native::seh`), probe-tested |
| Threads: `DLL_THREAD_ATTACH/DETACH`, `CREATE_SUSPENDED`, `SuspendThread`/`ResumeThread`/`GetThreadContext` (Mach), `WaitForMultipleObjects`, critical sections, SRW locks, condition variables | Done (`host_posix`, `host_posix/sync.rs`) |
| `xmem` physical pages (`XMemAllocatePhysicalPages`, map, scatter, `map_alias`, DirectStorage writes) on `PagePool`, `modules::xmem_physical` | Done on both hosts: one pool per allocation, one Mach memory entry on macOS; Wine keeps one view per run of consecutive pages. |
| The rest of `xmem` (`XMemVirtualAlloc`, `XMemVirtualQuery`, `XMemAlloc` and the hooks, working-set statistics, transfers), `modules::xmem_posix` | Done on macOS, on `mem::reserve_in` / `next_region` / `footprint`; served from the registry. Hooks are found by reading the mapped title's export table |
| DirectStorage (`modules::dstorage`) | Done on macOS: the scheduler and completion rules are unchanged; file reads are `pread` on its worker threads, destinations go through `write_physical` and `page_window`. Paths go through `host_posix::files::translate`, so virtual drives (`G:`, `T:`) work |
| Files: `CreateFile`, `ReadFile`, `WriteFile`, `SetFilePointer(Ex)`, `GetFileSize(Ex)`, `FindFirstFile`, attributes, virtual drives | Done (`host_posix/files.rs`) |
| Game-save recovery (`modules::xgamesave`) | Recovery selects the newest version with a readable manifest and a regular file for every listed blob. Older versions are removed only after that check. |
| Title-shipped DLLs (`native::dll`): msvcp140, vcruntime140, Bink, libHttpClient, ... | Done: mapped beside the exe in dependency order (a DLL is wanted unless our runtime serves its name, so the C++ runtime comes from the title's folder), relocated, own static TLS, bound through the same resolver (hle, then `host_posix`, then the other title DLLs' exports), `.pdata` added to the exception dispatcher, `DllMain` and TLS callbacks run in dependency order on the main title thread before the exe's own, `DLL_THREAD_ATTACH/DETACH` delivered (`DisableThreadLibraryCalls` honoured), `LoadLibrary`/`GetModuleHandle`/`GetProcAddress`/`GetModuleFileName` see them. Static imports and `GetProcAddress` follow the same export forwarders. Title targets keep their mapped addresses, host and HLE functions use title-callable bridges, and cycles or missing targets fail lookup. Late `LoadLibrary` maps, binds and starts a DLL on the calling thread. `--list-imports` binds them too and runs none of their code. A title DLL that stubbed imports come from but that is not in the folder is named on a `missing dll` line, with a warning to point victory at the whole game folder; `MicrosoftGame.config` is found whatever its case, and a warning says when it is absent (the title ID is then 00000000). Both explained tester report #104 |
| kernel32 and friends beyond the first slice (`host_posix/system.rs`) | Time and time zones, strings and locales, system information, mutexes, waitable timers, the thread pool, FLS, SLists, `InitOnce`, registry/ETW/COM/crypt32/bcrypt/user32 message stubs, `Get`/`SetEnvironmentVariable` over the process environment (names ignore case; the C runtime's `getenv` reads the same one, where Windows' CRT keeps a copy). The C runtime (`api-ms-win-crt-*`) is separate |
| `GetModuleHandle`/`LoadLibrary`/`GetProcAddress` on system DLLs (`kernel32.dll`, `api-ms-win-core-*`, `ucrtbase.dll`, ...) | Done (`host_posix/fake_dll.rs`): one stable handle per normalised name, a 64 KiB read-only region holding a minimal PE header (no sections, no exports) so header reads do not crash; `GetProcAddress` (name or ordinal) resolves through the binder's resolver and returns a cached bridge stub (`bridge::stub_for`), NULL with `ERROR_PROC_NOT_FOUND` otherwise; `GetModuleFileName` gives `C:\Windows\System32\<name>`; `FreeLibrary` succeeds |
| Universal C runtime (`api-ms-win-crt-*`, `ucrtbase.dll`) | Done (`host_posix/ucrt.rs`): about 700 exports, see below |
| Winsock (`host_posix/winsock.rs`) | Done: reference-counted startup/cleanup (final cleanup invalidates all handles and releases sockets once in-flight calls finish), sockets (a `SOCKET` is a handle of ours), connect/bind/listen/accept, send/recv/sendto/recvfrom (a truncated UDP receive copies the prefix, fills the requested sender address and reports `WSAEMSGSIZE`), `select`, `WSAPoll`, `ioctlsocket` (`FIONBIO`, `FIONREAD`), socket options with Windows constants mapped (`SO_LINGER`, timeouts, `TCP_KEEPALIVE`, ...), `getaddrinfo`/`getnameinfo`/`gethostbyname` with Windows layouts, `inet_*`, byte order, `WSAGetLastError` is `GetLastError` with `WSAE*` codes from `errno`. Imports by name and by ordinal (`#n`, Wine's `ws2_32.spec`). Same policy as `modules::net`: loopback only, `localhost` and IP literals only, wildcard binds narrowed. No overlapped I/O |
| WinHTTP (`host_posix/winhttp.rs`) | Done, offline: handles, options, timeouts, headers, status callbacks (`HANDLE_CLOSING` is delivered on close), `WinHttpCrackUrl`; `WinHttpSendRequest` fails with `ERROR_WINHTTP_CANNOT_CONNECT` and the calls that need a sent request fail with `ERROR_WINHTTP_INCORRECT_HANDLE_STATE`. Nothing leaves the machine |
| Media Foundation (`host_posix/mf.rs`) | `MFStartup`/`MFShutdown`/`MFGetSystemTime` work; `MFCreateAttributes`, `MFCreateMediaType`, `MFCreateSourceResolver` and the source readers fail with `MF_E_UNSUPPORTED_BYTESTREAM_TYPE` and a null object, so a title skips its video paths. No COM objects; AVFoundation is the way to a real reader |
| Audio decoder (`xapu.dll`, `modules::apu`) | Done on macOS: the same module as on Windows, its result event is a `host_posix` event handle |
| Spatial audio (`host_posix/wasapi/spatial.rs`, over `wasapi.rs`) | `ISpatialAudioClient` on the default render device: the title's objects are mixed to stereo in 10 ms passes into the queue the CoreAudio `AudioQueue` plays. The title's event is set by a clock of the stream's own (`Shared::tick`): a period apart, half a period apart while fewer than three periods are queued, and not at all while five are. The device does not set it: CoreAudio takes frames in cycles of its own (512 frames at 48 kHz on the Mac measured), so it asks for 10 ms buffers 10.7 ms apart with two back to back every 160 ms, and one event for those two left a period of silence. Panning is by azimuth only. |
| XAudio2 (`host_posix/xaudio2.rs`, `mixer.rs`, `coreaudio.rs`) | `XAudio2Create` (ordinal 1) returns a bridged `extern "win64"` `IXAudio2`. The bridge follows the Windows SDK’s one-byte packing. On x64, a 44-byte source buffer carries its callback context at byte 36, and a 20-byte voice state returns the sample count at byte 12. PCM and float source voices support buffer queues, loops, volume, channel volumes, output matrices and frequency ratios. All `CoreAudio` streams of the same `(rate, channels)` (XAudio2, WASAPI and Spatial Audio all open 48 kHz stereo float) share one hardware `AudioQueue` and mix in userspace (`#336`), so mid-run spatial or engine stream re-activations under world-load pressure attach without calling `AudioQueueNewOutput` / `AudioQueueStart` again or stranding the new stream on the silent clock; when opening the hardware queue itself, `AudioQueueStart` retries three times 250 ms apart, disposing and recreating the queue handle on each retry (`#140`, `#288`, `#336`), and reopens if `AudioQueueEnqueueBuffer` fails at runtime. Each pass calls registered engine start callbacks in order, source voice start callbacks with the byte shortfall, then voice and engine end callbacks after mixing. `StopEngine` pauses passes and `StartEngine` resumes them. Buffer, loop and stream notices still use the callback worker. A runtime queue enqueue failure raises `OnCriticalError`. `OnVoiceError` awaits a decoder that can fail during mixing. Effects, filters, full submix mixing and ADPCM/XMA/xWMA sources remain future work. |
| Graphics objects and window on macOS | Done (`victory-gpu` native host on Metal, see `docs/metal-backend.md`): every object `D3D12XboxCreateDevice` and its methods hand out passes `object::answer`, which gives it a bridged method table (`object::set_bridge`, set by `apps/victory/src/native_run.rs` from `victory_loader::native`; the table's length sits just before its first slot, `ClearDepthStencilView` is `extern "win64"` for its float). Slots nobody wrote log once and answer `E_NOTIMPL`. The runtime's physical-memory observer forwards to `native::pool_observer()`, fence events to `posix::set_event`. `victory run --execute` opens an `NSWindow` (1920x1080, "VIctory") over the host's `CAMetalLayer` on the main thread (`apps/victory/src/window.rs`, AppKit through `objc2::msg_send!`, a hand-driven event loop) while the title runs on its own threads; closing it exits the process. `--headless` presents into an offscreen layer instead |
| Remaining Win32 call sites in `victory-hle` and `victory-gpu` moved to the seam | Not started |

Run the tests with:

```sh
rustup target add x86_64-apple-darwin                 # once
cargo test -p victory-platform                        # arm64 host: memory, threads, sync
cargo test -p victory-platform -p victory-loader -p victory-hle --target x86_64-apple-darwin   # Rosetta host: adds the probe PE
WINE=... tools/macos/test-wine.sh -p victory-platform # the same conformance tests on the Win32 backend
```

`crates/victory-hle/tests/native_probe.rs` builds `tests/fixtures/native-probe/probe.c` with `tools/macos/build-native-probe.sh` (the gnullvm clang and lld, no CRT), maps it, binds it, runs it, and checks 16 things the probe reports in its exit code. The probe also imports a second fixture, `probe_dll.c` (built beside it as `victory-probe-dll.dll`): the test maps it with `native::dll`, and `probe_dll` checks its `DllMain` and TLS callback order, per-thread static TLS, thread notices, an exception raised in the DLL unwinding through its `__finally` to a handler in the exe (and from the exe to a handler in the DLL), and `GetModuleHandle`/`GetProcAddress` by name. The C++ runtime is not ours to build, so the throw is a Windows exception through `__C_specific_handler`, not `_CxxThrowException` through `__CxxFrameHandler`.

`victory-gpu`'s `memory` module and its tests are `#[cfg(windows)]` (`src/lib.rs`), so on macOS `cargo test -p victory-gpu memory::` runs 0 tests and passes; only CI's Windows job (`cargo test --workspace` on WARP) checks them. The two that compile pipelines and submit through the registered copies (`lists_share_a_table_and_copies_keep_their_views`, `a_submission_that_missed_leaves_the_copies_at_once`) hold one test lock, since together they once failed in `CreateRootSignature` and they share the copies' registry and frame counter.

The native probe's waits check must run as `x86_64-apple-darwin` (under Rosetta
on Apple Silicon); the arm64 binary only runs its two image-mapping tests.
Its critical-section try check holds the lock on the calling thread until the
competing thread finishes, rather than assuming it runs within an 80 ms sleep,
then requires a successful try after release.
Under contention, an SRW acquisition CAS can fail and then observe the previous
owner's release. The POSIX host retries acquisition if that observed state is
available to the caller; sleeping on an unlocked word can strand a waiter with
no owner left to wake it. `srw_does_not_sleep_on_an_available_lock_after_a_failed_try`
exercises those states directly, with a bounded failure guard and worker cleanup.
This preserves Windows' [shared-reader/exclusive-writer ownership semantics](https://learn.microsoft.com/en-us/windows/win32/sync/slim-reader-writer--srw--locks);
it does not add a fairness guarantee.

Thread-pool timer workers wake when a deadline is replaced, disarmed, or closed.
`WaitForThreadpoolTimerCallbacks` waits for queued and running callbacks. Its
cancel flag drops queued callbacks and leaves future deadlines armed.

## Function pointers we hand to title code, and title pointers we call

Title code runs with GS = its TEB, ours with GS = the host's TSD, and the two ABIs differ, so every pointer crossing needs a bridge.

* **Objects and method tables.** When an HLE object (first word = method table) is first handed to the title, `victory-hle::title::expose` calls `native::expose_object`, which replaces the table word, in place, with a bridged copy: each slot is a bridge stub for the host function in it (`extern "win64"` ones keep their ABI), null slots stay null, and 64 extra slots answer `E_NOTIMPL` and log the area and slot. A title that calls a slot past the end of one of our tables would otherwise read whatever follows the static (often zero: a jump to address 0). Copies are cached per table address. `this` is unchanged: the title gets the object's own address, so methods find their state as before. The price is that Rust must not call an exposed object through its table word (nothing does outside tests, and `expose` does nothing until an image is mapped, so unit tests are unaffected). Applied to `xgameruntime::Object` (`QueryApiImpl`, DirectStorage objects), GameInput hub, devices and readings, XG texture computers and the ACP. `victory-gpu`'s D3D12 objects exist only on the Windows host path today; the Metal backend must expose its objects the same way.
* **Title callbacks.** `victory-hle::title::call(f, args)` calls a callback pointer: through `call_win64` (GS = TEB) when `f` is in a mapped title image, directly when it is one of ours (tests and internal completions pass Rust functions). Used for XTaskQueue and XAsync callbacks, providers and completion routines, monitors, GameInput device callbacks, game-save enumeration callbacks, `XMemAlloc` hooks and the unhandled-exception filter. Thread-pool, `InitOnce`, atexit, qsort, thread procs, TLS callbacks, SEH handlers already used `call_win64`.

## Which Win32 APIs the loader and HLE depend on

Counts are call sites (a call site can be a test). The macOS column is what the native host uses or will use.

### Memory

| Win32 | Where | macOS |
|-------|-------|-------|
| `VirtualAlloc`, `VirtualFree`, `VirtualProtect`, `VirtualQuery(Ex)` | `victory-loader` (`crash.rs` 18, `masked.rs` 12, `tls.rs`), `victory-hle` `xmem.rs` (31), `dstorage.rs`; `victory-gpu` (`watch.rs` 59, `texture.rs` 14, `host.rs` 13, `shadow.rs` 7, `memory.rs`, `list.rs`, `copystat.rs`, `draw.rs`) | `mach_vm_allocate` (reserve), `mach_vm_protect` (commit and protect), `mach_vm_deallocate`, `mach_vm_region` (query) |
| `VirtualAlloc2` with `MEM_RESERVE_PLACEHOLDER`, `MapViewOfFile3`, `UnmapViewOfFile2`, `CreateFileMappingW` (`SEC_RESERVE`) | `xmem.rs`: `XMemAllocatePhysicalPages`, `XMemMapPhysicalPages` and scatter, `XMemVirtualAlloc` | One Mach memory entry per physical-page pool (`mach_make_memory_entry_64`), mapped with `mach_vm_map` at fixed addresses (`VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE`) |
| `MEM_WRITE_WATCH`, `GetWriteWatch`, guard-page tracking with a vectored handler | `victory-gpu/src/watch.rs` | Not needed once the GPU reads title memory directly (zero-copy). Dirty tracking, if wanted, is `mach_vm_protect` plus a Mach exception handler |
| `FlushInstructionCache` | loader patches | no-op on x86-64; `sys_icache_invalidate` on arm64 |
| `LoadLibraryExW(path)` of the prepared image | `windows.rs` | not used: `native::image` maps the PE itself |

Why the Wine path is slow here: one 64 KiB view per page (`MapViewOfFile3`) makes every `VirtualProtect` cost a wineserver round trip. The platform page pool avoids it, since one pool is one VM object and a protect over a range of mappings is one call (tested in `one_protect_call_covers_many_mappings_of_a_pool`).

### Threads and synchronisation

| Win32 | Where | macOS |
|-------|-------|-------|
| `CreateThread`, `GetCurrentThreadId`, `SuspendThread`, `ResumeThread`, `GetThreadContext`, `SetThreadPriority`, `NtQueryInformationThread`, `Sleep`, `SwitchToThread` | loader (`threads.rs`, `stacks.rs`, `crash.rs`), HLE (`kernel.rs`, `apu.rs`, `audio`, `lifecycle.rs`), GPU (`queue.rs`) | pthreads (through `std::thread` for stack size and name), `pthread_threadid_np`, `thread_suspend` and `thread_get_state` on the Mach thread port for suspend and context, `pthread_setschedparam` |
| `CreateEventW`, `SetEvent`, `ResetEvent`, `CreateSemaphoreW`, `WaitForSingleObject`, `WaitForMultipleObjects`, `CloseHandle`, `DuplicateHandle` | HLE (`lifecycle.rs`, `dstorage.rs`), GPU (`fence.rs`, `host.rs`) | `victory_platform::sync::{Event, Semaphore}` behind a handle table (`host_posix.rs`). `WaitForMultipleObjects` across mixed kinds needs one waiter structure: events and semaphores register on it, files and sockets use `kqueue`, timers use `EVFILT_TIMER` |
| `WaitOnAddress`, `WakeByAddress*` | std and title code | `os_sync_wait_on_address` (macOS 14.4 and later) |
| Critical sections and SRW locks | inline in the title's CRT, over `ntdll` | `RtlEnterCriticalSection` and `RtlAcquireSRWLock*` on `os_unfair_lock` or the wait-on-address primitive; not yet reached |
| DLL thread notices (`DLL_THREAD_ATTACH` through a TLS callback registered in `.CRT$XLY`) | `victory-loader/src/threads.rs` | The Windows loader calls each thread's callbacks for us today. Natively `spawn_title_thread` is the one place threads start in title code, so it must send the notices. Not yet done |

### Files

| Win32 | Where | macOS |
|-------|-------|-------|
| 27 path-taking calls (`CreateFileW/A`, `CreateFile2`, `DeleteFile*`, `FindFirstFile*`, `GetFileAttributes*`, `MoveFileExW`, `CreateDirectoryW`, `GetDiskFreeSpace*` and the C runtime's `fopen`, `_wopen`, `_stat64i32`, ...) | `victory-hle/src/modules/files.rs` rewrites drive paths, then calls the host | `open`, `stat`, `opendir`/`readdir` (or `getattrlistbulk`), `rename`, `statfs`. Paths go through the same drive rewrite; wide to UTF-8 conversion is the new part |
| `ReadFile`, `WriteFile`, `SetFilePointerEx`, `GetFileSizeEx`, `FlushFileBuffers`, overlapped I/O with events or completion ports | `files.rs`, `dstorage.rs`, `storage.rs` | `pread`, `pwrite`, `fcntl(F_NOCACHE)`; overlapped I/O on a worker pool, or `kqueue`/`dispatch_io` for DirectStorage's queues |
| `CreateFileMappingW` on files, `NtQueryVolumeInformationFile` | `dstorage.rs`, `files.rs` | `mmap`, `fstatfs` |
| `CreateHardLink` | blob cache (`victory-gpu`) | `link` (APFS has no 1024-link limit; see `docs/macos.md`) |

The CRT's `rename` and `_wrename` use Darwin's `renamex_np` with `RENAME_EXCL`. If the filesystem returns `ENOTSUP`, the shim checks the destination without following symlinks, then renames. This fallback can overwrite a destination created between the check and the rename. Both paths report `EEXIST` when they detect an existing destination, including a dangling symlink. [MSVC documents `EACCES`.](https://learn.microsoft.com/en-us/cpp/c-runtime-library/reference/rename-wrename?view=msvc-170)

### Exceptions: SEH and vectored handlers

| Win32 | Where | macOS |
|-------|-------|-------|
| `AddVectoredExceptionHandler` | `crash.rs` (reporter), `watch.rs` (write-guard faults: `EXCEPTION_ACCESS_VIOLATION`, `EXCEPTION_CONTINUE_EXECUTION`), `masked.rs` (resumes patched stores) | `sigaction(SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGTRAP)` with `SA_SIGINFO | SA_ONSTACK`, translating `ucontext` into a Windows `CONTEXT` and `EXCEPTION_RECORD`. Where signals are too coarse (a fault inside `os_sync`, debugger interplay), a Mach exception port with `EXCEPTION_DEFAULT | MACH_EXCEPTION_CODES` and `thread_get_state` |
| `SetUnhandledExceptionFilter`, `RaiseException` | `kernel.rs`, `crash.rs`, title CRT | Last in the handler chain; `RaiseException` becomes a `longjmp`-free walk of the same chain on the calling thread |
| `RtlLookupFunctionEntry`, `RtlVirtualUnwind`, `RtlCaptureContext`, `RtlAddFunctionTable`, `RtlCaptureStackBackTrace` | `crash.rs` (stack walks), title SEH and C++ exceptions | Pure computation over the image's `.pdata` and `UNWIND_INFO`; the walker in `crash.rs` already does it from bytes and moves over. Windows' dispatch (`RtlDispatchException`, `RtlUnwindEx`, `__C_specific_handler`) must be ours, since the OS no longer does it |

Known Rosetta constraint, from `docs/macos.md`: a fault inside a masked or `vcvtps2ph` store cannot be resumed, so `masked.rs` patches those stores. The same patching applies natively.

### TLS

| Win32 | Where | macOS |
|-------|-------|-------|
| Static TLS (`gs:[0x58]` array, `_tls_index`, TLS directory, TLS callbacks) | `victory-loader/src/tls.rs` redirects exe loads; `victory-pe` reads the directory | `native::teb` builds the array and per-thread blocks from each image's TLS directory and assigns each image its own index, so the redirect is not needed |
| `TlsAlloc`, `TlsGetValue`, `TlsSetValue`, `TlsFree`, `FlsAlloc`... | title and C runtime | `host_posix.rs`: 64 slots at `TEB+0x1480`; `TlsFree` zeroes the slot in every live TEB (`teb::clear_tls_slot`), so a slot handed out again reads 0. `Fls*` (`host_posix/system.rs`) is per host thread, with a generation per slot so a reused slot reads 0 too; its destructor callbacks and the expansion slots are not done |
| `GetLastError`, `SetLastError` | everywhere | `TEB+0x68` |

### Time

| Win32 | Where | macOS |
|-------|-------|-------|
| `QueryPerformanceCounter` and `Frequency`, `GetTickCount(64)` | HLE `runtime.rs`, `xgameruntime.rs`, `kernel.rs`, GPU `queue.rs` | `mach_absolute_time` with `mach_timebase_info` (or `clock_gettime_nsec_np(CLOCK_UPTIME_RAW)`); `host_posix.rs` uses `Instant` with a 1 GHz counter |
| `GetSystemTimePreciseAsFileTime`, `GetLocalTime` | HLE | `clock_gettime(CLOCK_REALTIME)` and the 1601 epoch offset |
| `Sleep`, waitable timers | HLE | `nanosleep`; `EVFILT_TIMER` for waitable timers |

### Not in these groups, still needed

Window and input (`CreateWindowExW`, message loop, XInput; `lifecycle.rs`, `gameinput.rs`) go to AppKit and `GameController`. Media Foundation video (`media.rs`) would go to AVFoundation. (Sockets, audio and the audio decoder are done: see the table above.) Crypto (`bcrypt`, `crypt32`) goes to CommonCrypto and Security. These are each separate pieces of work, after the core is up.

## The platform seam

`crates/victory-platform` has one API and two backends, chosen by `cfg`. It is plain functions and types, not a trait: nothing needs to be generic over the OS at run time, and the title-facing code calls the same names either way.

```rust
// mem: all unsafe, all return io::Result
page_size() / granularity()               // macOS: the page size; Windows: 64 KiB
reserve(at: Option<usize>, len)           // no access; `at` exactly or fail
alloc(at, len, Protect)                   // reserve and commit in one step
commit(addr, len, Protect)                // inside a reservation
protect(addr, len, Protect) -> Protect    // returns the previous protection
decommit(addr, len)   release(addr, len)  // Windows: the whole reservation
query(addr) -> Option<Region>             // VirtualQuery / mach_vm_region
PagePool::new(len)                        // one OS memory object
pool.map(offset, len, at, Protect)        // map any part of it, anywhere or at `at`
unmap(addr, len)   flush_icache(addr, len)
// thread
spawn(name, stack_size, FnOnce() -> u32) -> Thread    Thread::{id, join}    current_id()    sleep()
// sync
Event::{new(manual, initial), set, reset, wait(timeout)}    Semaphore::{new, release, wait}
wait_on_address(&AtomicU32, expected, timeout)    wake_one    wake_all
```

`Protect` wraps the raw OS value (`PAGE_*` or `VM_PROT_*`) so that a value `VirtualProtect` returned can be passed back as it came; use the constants (`READ`, `READ_WRITE`, `READ_EXECUTE`, ...).

Two documented differences between backends. On Windows `PagePool::map` at an address needs that range free (it makes a placeholder to map over), where on macOS it replaces what is there, as `MAP_FIXED` does. And Windows addresses are 64 KiB granular where macOS ones are page granular (4 KiB under Rosetta, 16 KiB natively); `host_posix::VirtualAlloc` makes up for it by reserving a granule more and giving the ends back.

What moved so far: `windows.rs` (IAT slot writes), `thunks.rs` (import stub block) and `tls.rs` (thunk page, code patching) use `mem`, and so does the physical-page half of `xmem`. The Wine tests of `victory-loader` and `victory-hle` pass unchanged. The rest follows the order of the tables above: `crash.rs` and `masked.rs` (protect and query), then threads and events in HLE and GPU, then `watch.rs`, which the native host drops.

`PagePool` also has: `base()` (the pool's permanent whole mapping; lazy on Windows, where it can fail for a huge pool), `window(offset, len)` (bytes through `base`, or a view of their own when `base` failed), `map_over(offset, len, at, prot)` (map over part of the caller's reservation, a placeholder on Windows), `mem::unmap_over` (back to no access, or a placeholder), `new_lazy` (Windows: reserve only, commit with `mem::commit`) and, on macOS, `memory_entry()`.

Under Wine `xmem` still maps one view per run of consecutive pages the title passes in one call, so a title that maps page by page (scatter, `CopyPageMappings`) still pays one view per 64 KiB. Merging those needs a mapping model that is not page granular, which the write-guard code (`watch.rs`) assumes; left as it was.

## The native loader

### Mapping (`native::image`, any macOS host)

`NativeImage::map` parses the PE (`victory-pe`), reserves `SizeOfImage` at the preferred base (`0x1_4000_0000` for the probe, as for a console title) or anywhere if that is taken, copies the headers and sections, and applies base relocations (`DIR64`, `HIGHLOW`). `finalize` sets page protections from section flags once imports are bound, taking the union where a host page holds two sections. The preferred base only works if it is free; the host binary sits at `0x1_0000_0000` and must stay below about 1 GiB. Nothing here runs title code or depends on the CPU, so the recompiler's arm64 host maps images the same way.

For ordinary and delay-loaded imports, the PE parser follows the RVA of each DLL name, lookup table and hint/name entry independently. A linker can place them in different sections from the import descriptor.

### TEB and GS under Rosetta (`native::teb`)

Title code reads the TEB through `gs:`: `gs:[0x30]` (self), `gs:[0x58]` (static TLS array), `gs:[0x60]` (PEB), `gs:[0x10]` (stack limit), `gs:[0x68]` (last error), `gs:[0x1480+]` (TLS slots). What was found out, by experiment (`M5 Pro`, macOS 27, x86-64 process under Rosetta):

1. Rosetta gives an x86-64 process the macOS ABI: `gs:` is the pthread's thread-specific data (TSD) array, with `pthread_self()` in slot 0. Slots 6, 11 and 12 (the offsets `0x30`, `0x58`, `0x60`) read as zero in a bare process, but 10 and up are libSystem's own pthread keys, 8 bytes each. A dynamic key starts at 258. Writing title data into those slots would collide with libc as soon as it uses them. Slot 1 (`0x08`, stack base) is `errno` and slot 2 (`0x10`, stack limit) is the Mach reply port, which are in use.
2. Rosetta implements the machdep call `thread_fast_set_cthread_self` (syscall `0x3000003`, `rdi` = the new GS base) for x86-64 guests, from which Wine's macOS port gets its own TEB. It works from inline assembly, with no entitlement. A pair of calls costs about 370 ns (190 ns each), measured in a loop.
3. The base to restore is not `pthread_self()`: it is the address of the TSD array inside the pthread structure, `pthread_self() + 0xE0` here on the main and secondary threads alike. Restoring `pthread_self()` itself as the base breaks `pthread_setspecific` and the process dies later in unrelated code. The offset is not an API: the structure also holds a stray word equal to `pthread_self()` at `+0xB0`, which a first version of the search took, and which crashed the process at thread exit. `host_tsd_base` therefore takes the address whose first 12 words equal what `gs:[0..96]` reads.
4. `rdgsbase` was not tried; the base is found by the search above.

Decision: each thread has two GS bases, the host's (pthread TSD) while host code runs and its own TEB while title code runs, swapped at each crossing by the bridge. The alternatives and why they lose:

| Option | Cost | Why not |
|--------|------|---------|
| Write TEB fields into free TSD slots, no swap | none | `0x08`, `0x10` and `0x58`/`0x60` collide with `errno`, the reply port and libSystem keys; `0x1480` (TLS slots) lands among dynamic pthread keys |
| Patch every `gs:` access in the title (as `tls.rs` and `masked.rs` patch) | patch time; the game has about 53,000 `gs:[0x58]` loads alone | Fragile, and the recompiler will make it moot: it lowers `gs:` to a register-relative access |
| Swap per crossing (chosen) | 370 ns per host call and per callback | Simple and exact; every `gs:` offset works. The cost is the first thing the recompiler removes |

At 370 ns a crossing, 100,000 host calls per frame cost about 37 ms. The Wine path pays far more per call (see the profile in the task), and a title calls the host mostly for `Sleep`, events, memory and the console API, not per draw. Cheaper paths for hot calls (a TEB-only function such as `GetLastError` or `TlsGetValue` can be inlined into the stub with no swap) are a next step.

`ThreadTeb` (in `teb.rs`) is a `0x2000`-byte block with the fields above, `StackBase` and `StackLimit` from `pthread_get_stackaddr_np`, `ClientId`, a pointer to the thread's TLS array, a shared fake PEB (`ImageBaseAddress` at `0x10`), and, at `0x1F00` (unused by Windows), the thread's host GS base for the bridge to swap back to. Every host thread that calls into title code gets one on first use (`teb::current`).

### Static TLS

`register_tls` gives each image with a TLS directory the next index, writes it to the image's `_tls_index` (the TLS directory's `AddressOfIndex`), and records the template. Each thread's TEB gets an array `[block_for_image_0, block_for_image_1, ...]`, each block a copy of the template plus zero fill, so `mov rax, gs:[0x58]; mov rax, [rax + _tls_index*8]; add rax, SECREL(var)` works for an exe as for a DLL (the Wine path needs `tls.rs` to redirect exe loads because Windows gives an exe index 0 by rule; here there is no such rule). Images must be registered before threads that use them start; a thread made earlier has no block for a later image. The probe checks that a thread gets a fresh copy (`100`, not the main thread's `101`), through `CreateThread`.

### The calling-convention bridge (`native::bridge`)

Title to host (`victory_bridge_to_host`, reached through a 32-byte stub per import: `mov r10, target; mov r11, context; mov rax, bridge; jmp rax`):

- the stub keeps the Windows return address and shadow space; the bridge saves `rbx`, `rdi`, `rsi`, `r12`-`r14` and `xmm6`-`xmm15` (the Windows ABI makes these the callee's to keep, the System V ABI does not), spills `rcx`, `rdx`, `r8`, `r9`;
- it switches GS to the host base held at `TEB+0x1F00`, loads `rdi, rsi, rdx, rcx, r8, r9` from the four spilled registers and the first two stack arguments, copies stack arguments 7 to 12, and calls the target with `al = 0`;
- it switches GS back to the TEB, restores the saved registers and returns. `rax` and `xmm0` pass through unchanged, since both ABIs return there.

The bridge covers up to 12 integer or pointer arguments. A function with `float` or `double` arguments cannot be remapped without its signature, because the two ABIs number the float registers differently once an integer comes first. Those are written `extern "win64"` and registered with `declare_win64(address)`; they go through `victory_bridge_win64`, which swaps GS and nothing else (up to 8 arguments; floats stay in `xmm0..3`). The probe does this with `ProbeScale(double, int)`. A float return needs nothing.

An unresolved import gets a stub whose context word is its `ImportSite`; the bridge hands the site to the handler in place of the first argument, which logs (`ReturnZero`) or aborts (`Trap`), the same policies as the Wine path. The probe checks the names reach the report and that `ReturnZero` returns 0. Once per bound image (late-loaded DLLs included), `native imports bound` names them at warn level as `dll!symbol` (`dll!#n` for an ordinal) in its `unresolved` field, so a log shows what a DLL lacks before any of it is called; with nothing missing the line stays at info.

Host to title (`call_win64(fn, &[u64])`): four register arguments, the rest on the stack above 32 bytes of shadow space, 16-byte alignment, GS to the thread's TEB, call, GS back. Used for TLS callbacks, entry points, thread start routines and every callback title code hands the host. It nests: title, host, title again, with an explicit base each time rather than a toggle. A test (`the_bridge_preserves_windows_callee_saved_registers`) runs hand-assembled Windows-ABI code that sets `rdi`, `rsi` and `xmm6`, calls a host function that clobbers all three, and checks they survive.

### Imports and the HLE

`native::bind_imports` takes an `ImportResolver` (the same trait the Wine path uses, so `victory_hle::HleResolver` works unchanged), writes a stub address into each IAT slot (title exports are bound directly), and reports counts. `HostPolicy` on macOS resolves allowed DLLs (`kernel32`, `kernelbase`, `api-ms-win-core-*`) to `victory-hle::host_posix`, which is the first slice of "the host's own Win32, reimplemented on POSIX": `GetLastError`, `SetLastError`, ids, time (`QueryPerformanceCounter`, `GetTickCount(64)`, `Sleep`), `VirtualAlloc/Free/Protect`, `TlsAlloc/Free/GetValue/SetValue`, events, semaphores, `WaitForSingleObject`, `CloseHandle` and `CreateThread` (title threads), over a handle table. Everything else lands in the unimplemented-import stub, named. This module is x86-64 only for now because it reads the TEB; once the recompiler defines its thread context it moves behind a `current_teb()` that both hosts provide.

The HLE functions are `extern "system"`, which is System V on macOS (x86-64 and arm64 alike), so no change to the 100+ existing HLE modules is needed to bridge them. The ones that compile on macOS today (the portable modules: `kernel`, `xgameruntime`, `gameinput`, `d3d12x`, `audio`, `dsp`, `xg`, `rpcrt4`) are in the registry; `files`, `xmem`, `lifecycle`, `net`, `media`, `dstorage`, `apu`, `xsystem` and `fidelityfx` are `cfg(windows)` and are the porting backlog.

## Interfaces for the Metal backend

Goal: `victory-gpu`'s Metal backend wraps title memory pages as `MTLBuffer` objects with no copy and no shadow.

1. **One VM object per physical-page pool.** `XMemAllocatePhysicalPages` should create one `PagePool` per pool (instead of one section with a 64 KiB view per page). A `PagePool` is one Mach memory entry from `mach_make_memory_entry_64(MAP_MEM_NAMED_CREATE)`: anonymous, zero filled, committed on first touch. `XMemMapPhysicalPages` and `XMemVirtualAlloc` map ranges of it into the title's address space with `PagePool::map(offset, len, Some(address), prot)`. Any number of mappings, at any addresses, of any part of it are the same physical pages.
2. **Stable addresses.** A mapping stays at its address until the title unmaps or remaps it. The title's virtual addresses are the CPU's virtual addresses (identity), so a GPU address the title holds is already a pointer. Remapping a range (`XMemMapPhysicalPages` over mapped pages) replaces the pages at that address, which is the moment a backend must drop and rebuild any `MTLBuffer` over it (`title_memory_remapped` in `victory-gpu`).
3. **Alignment.** Map at and in multiples of 16 KiB (`vm_kernel_page_size`, also under Rosetta, where `getpagesize()` says 4 KiB). Note that Rosetta reports a 4 KiB page size, so two reported 4 KiB pages cannot hold the two 16 KiB buffers used by the descriptor-table test; that test sizes its arena as `(2 * 16 KiB).div_ceil(page_size())` pages, so it always holds 32 KiB. Checked on an M5 Pro with macOS 27 (a short Objective-C program, not in the repository, built for arm64 and for x86-64 under Rosetta): `newBufferWithBytesNoCopy` over a pool mapping returns a buffer whose `contents` is the same pointer, for the whole mapping, for a 4 KiB-aligned and a 16 KiB-aligned sub-range, and for a mapping of a sub-range of the pool at another address. A write through a buffer over mapping B is seen through mapping A at once (one VM object). Only the 16 KiB multiple is guaranteed to stay valid on other OS versions.
4. **What the backend may assume.** Memory is `MTLStorageModeShared`. CPU and GPU see one copy, so the shadow copies and the copy-back disappear, and so does `victory-gpu/src/watch.rs` (write-guard tracking and its page-tracking lock). Ordering is by command buffers and fences only: a CPU write the title makes before it submits is visible to that submission, and the title's own fences order the rest. Create buffers with `hazardTrackingModeUntracked`; the title already tracks hazards.
5. **Sizes.** `device.maxBufferLength` bounds one `MTLBuffer`; wrap each pool mapping (or each large allocation's mapping) separately and keep an address-to-buffer interval map keyed by the mapping's start. Pool mappings that are contiguous in address are still separate VM entries, so a buffer cannot span two mappings; the backend should ask for allocations large enough that they are one mapping (`XMemVirtualAlloc` of a range is). The native host does not wrap title mappings: it wraps each pool's own mapping once (`native/memory.rs`), so a title range may run over several title mappings when each follows the one before it both in title memory and in the same pool, which is how the 64 KiB pages of one allocation are reported. `PoolTable::resolve` follows such mappings and gives one pointer into the pool; a range over a gap, an empty mapping, two pools, or mappings that are not next to each other in the pool is refused. Such a range is not lost: `NativeHost::resolve` then shows it through a buffer of its own (`NativeHost::span`): the range's 64 KiB pages, as they are mapped now, side by side in an alias made with `mach_vm_remap` from the pools' own mappings (`victory_metal::mem::Stitch`, `ComputeBackend::wrap_title_span`), wrapped by one `MTLBuffer` whose deallocator unmaps the alias; pages the title has not mapped read as zeros, a view inside an existing span reuses it, and the alias is made again when the title maps the range differently (the old buffer is kept for the run: a heap entry may still name it). The title needs this: its culling shaders take the scene from one buffer view of 174 MiB over a whole arena whose pages are three runs of one pool that are not next to each other; with that view null they read an empty scene and the GPU-driven path drew nothing (shadow atlas 0.8% written, 97% with the view). Span buffers follow the title's memory (`NativeHost::refresh_spans`, at the start of every submission, one comparison when the pool table did not change): when it changed, each span's layout is compared with the range as it is mapped now; heap entries that show a span whose layout changed or whose buffer was replaced (`NativeHeap::spanned`: entry to span and buffer version) are mirrored again, which makes the span again; entries left with the null view because their memory was unmapped (`NativeHeap::unmapped`, at most 4,096 a heap) are tried again; a span no entry asked for again is dropped. This matters for entries no bound table covers (a shader loads them from the heap itself), which nothing else writes again. A replaced span buffer is kept until the work submitted before it was replaced has finished (`ComputeBackend::work_done`; a backend that cannot tell keeps 64 submissions, `SPAN_GRACE`); see docs/hang-notes.md. Test: `heap_tests::a_heap_entry_outside_every_table_shows_pages_mapped_after_the_view_was_made` (a view written while its range is unmapped reaches the first page, then a second page, a page mapped in place of it, and loses a page unmapped, with no write of the view in between).
6. **Protection.** The CPU side can set a mapping `READ` while a buffer over it is live; `PagePool::map(.., Protect::READ)` makes a read-only alias (for CPU-side guards or for the GPU's read-only use) of pages another mapping writes.

Provided (`victory_hle::modules::xmem_physical`, branch `native/host-mem`):

- Every `XMemAllocatePhysicalPages` makes one pool (`PagePool`). `pools()` lists them as `PoolInfo { id, base, len, memory_entry }`: `base` is the pool's own read-write mapping of all of it, 16 KiB aligned (also under Rosetta), made with the pool and never moved, protected or unmapped while it lives; `memory_entry` is the Mach entry (a send right the pool owns).
- `set_observer(Some(Arc<dyn Observer>))` delivers `pool_created`, `mapped(at, len, &PoolInfo, pool_offset)`, `unmapped(at, len)` and `pool_released`, synchronously and under the page-table lock (no calls back into `xmem`). A backend that starts late wraps `pools()` and then hears the rest. On Windows the same events fire, next to `victory_gpu::title_memory_remapped`.
- Title mappings are `mach_vm_map` of a run of the pool over the title's reservation (`FIXED | OVERWRITE`), one call per run. Unmapping a page leaves no access, and cuts a larger mapping in two without touching the rest (no event for what stays). A title address is an alias only: the buffer over `base` serves every address showing that pool, from the table the events build.
- Two points differ from item 4 above. A pool is not process-lifetime: when the title has freed every page and unmapped every view, `pool_released` fires and `base` is unmapped right after it returns, so the backend must drop its buffer there (a pool kept for good would keep the memory of a freed 6 GiB allocation). And `base` is not itself a title address: the GPU address of a page is its title address, translated through the table.
- Only 64 KiB aligned title addresses are accepted by `XMemMapPhysicalPages`, as on Windows.
- `XMemFreePhysicalPages` gives page numbers back, and `XMemAllocatePhysicalPages` takes the lowest freed numbers first, then new ones (`Physical::number`). A number whose page a view still shows waits until the last such view is unmapped (`pinned`), so a title mapping a number never reaches two pages. Numbers used to only grow, and the title keeps them in 25 bits (`number >> 4` in 21): past about 128 GiB allocated since start-up, live numbers were rebuilt as other pages' (issue #15). Now they stay under 25 bits while under 128 GiB of pages live at once, or are kept mapped.

## Interfaces for the recompiler

The recompiler produces arm64 code for the title's functions and runs it in an arm64 host process with the same loader, runtime and HLE. What it can rely on:

1. **Guest addresses are host addresses.** `NativeImage::map` is arch-neutral and maps the image at its preferred base (the arm64 host binary must also stay clear of `0x1_4000_0000` and up; use a linker `-image_base` or a custom segment layout if it does not). Title pointers can be passed to HLE functions as they are, and `PagePool` mappings give the same identity for GPU and physical-page memory. Recompiled code is keyed by guest RVA, so the `.pdata` function table, vtables, jump tables, and the IAT stay valid.
2. **Calling an HLE entry point.** Today the registry holds addresses (`registry()` returns `HleExport { name, address }`) of `extern "system"` Rust functions: System V on x86-64, AAPCS64 on arm64, both the host's C ABI. The recompiled caller reads the Windows x64 argument registers from its virtual register file (`rcx, rdx, r8, r9`, then the stack above the 32-byte shadow space), calls the function with them as native integer arguments (`x0..x7`, then the stack), and writes `rax` from `x0` (and `xmm0` from `d0` for a float return). No GS swap, no register saving beyond what recompiled code does for its own state. To do this for floats the recompiler needs each export's signature class; add `sig: &'static str` to `HleExport` (for example `"pp,i->i"`), filled by `hle_export!` from the Rust signature, with the `extern "win64"` exports marked. Until then only integer and pointer signatures can be called.
3. **Imports.** `bind_imports` and `ImportResolver` are reused as they are; the recompiler gives the resolver its own stub generator instead of `StubBlock` (a native call stub for an arm64 host, or a direct branch).
4. **TLS and the TEB.** Recompiled code lowers `gs:[off]` to `[teb_base + off]`, with `teb_base` in a reserved register or in the thread context struct passed to every recompiled function. The layout is the one in `native::teb` (`OFF_*`): `0x30` self, `0x58` TLS array, `0x60` PEB, `0x68` last error, `0x1480` TLS slots, `0x08` and `0x10` stack bounds. `teb::register_tls` and the per-thread block construction (`ThreadTeb::new`) move to be arch-neutral; they have nothing x86-specific except the `host_tsd_base` search, which an arm64 host does not need (there is no second GS base, so the bridge's swap disappears, and a host call is a plain call).
5. **Threads.** Title threads start through `spawn_title_thread`, which the recompiler replaces with a version that allocates the thread's context, sets the stack, and enters recompiled code at the start routine's address.
6. **Exceptions.** A fault in recompiled code arrives as `SIGSEGV` or `SIGBUS` with a host PC. The recompiler gives the host a side table from host PC ranges to guest RIP and a way to rebuild the guest register file (as `Mach` thread state or from the saved context), so the host can run the vectored-handler chain with a Windows `CONTEXT` and `EXCEPTION_RECORD`, and either resume (`EXCEPTION_CONTINUE_EXECUTION`: re-enter at the recompiled block for the faulting guest instruction) or unwind. C++ and SEH unwinding use `.pdata` and `UNWIND_INFO` over the guest context (the walker in `crash.rs` is portable and moves into `native`), and handler and `__finally` addresses are guest addresses of recompiled functions. `RaiseException` and the HLE's own failures enter the same dispatcher.
7. **Self-modifying and patched code.** `masked.rs` patches (stores Rosetta cannot resume) are unneeded under the recompiler, which lowers them itself.

## Exceptions, threads and files on macOS (`native::seh`, `host_posix`)

**Signals, not a Mach exception port.** A SIGSEGV/SIGBUS/SIGILL/SIGFPE/SIGTRAP handler (on the thread's alternate stack) tells title code (GS = TEB) from host code (GS = TSD) by `gs:[0x30]`, copies the thread state into a Windows `CONTEXT` and `EXCEPTION_RECORD` on the thread's own stack, and redirects the thread to `victory_exception_entry`. Nothing runs in signal context, there is no second thread or `thread_get_state`, and the faulting registers are exact. The entry switches GS to the host base, then `dispatch` runs the vectored handlers, then walks the frames (`unwind::lookup`/`virtual_unwind`, the x64 unwinder incl. epilogues and chained info) calling each language handler (`__C_specific_handler` is ours: scope tables, `__except` filters, `__finally` via `RtlUnwindEx`), then the unhandled filter. Title handlers run through `call_win64` (GS = TEB, host base restored after); continuing or unwinding ends in `victory_restore_context`, which sets the TEB last. `RtlCaptureContext` and `RaiseException` are Windows-ABI assembly bound with no bridge (`declare_direct`). Access violations carry the read/write flag and address (`info[0]`, `info[1]`); macOS's `si_code` numbers for SIGFPE differ from Linux's. A fault in host code is not dispatched (chained to Rust's handler, then default); that and debugger interplay are what a Mach exception port would add.

The probe must be built with `-fasynchronous-unwind-tables -fexceptions -Xclang -fasync-exceptions` (gnullvm clang supports `__try/__except/__finally`; without async EH clang drops the `__except` around plain loads and stores).

Limits: `RtlUnwindEx` unwinds from the exception being dispatched on the thread (a call from title code outside a dispatch returns); C++ handlers (`__CxxFrameHandler`) are not provided; unwinding stops at host frames (a host function that calls back into title code is not crossed); no stack-overflow handling; `SetThreadContext` is not done.

**`DebugBreak`** is `RaiseException(EXCEPTION_BREAKPOINT, 0, 0, NULL)` for its caller (`_victory_DebugBreak`, a tail call into `_victory_RaiseException`), so a vectored handler or `__except` takes it and, with none, it is unhandled as on Windows; it is not a no-op. Guess: Windows runs an `int3` inside `DbgBreakPoint`, so its record names that address and has one parameter (0); here the address is the caller's return address, the record has none, and a handler that continues resumes after the call.

**`FormatMessageW`** (`host_posix/system.rs`) does the part Microsoft Learn documents that a library uses: `FROM_SYSTEM` (an `HRESULT` of a Win32 error too), `FROM_STRING` with `%1`..`%99` inserts (`!s!`, `!ls!`, `!ws!`, `!d!`, `!i!`, `!u!`, `!x!`, `!X!`) and the escapes `%0`, `%n`, `%t`, `%%`, `%.`, `%!`, `% `, `IGNORE_INSERTS`, `ARGUMENT_ARRAY` or a `va_list`, `ALLOCATE_BUFFER` (leaked, as `FormatMessageA`'s: `LocalFree` keeps nothing to free) and `MAX_WIDTH_MASK`, which drops the system text's closing line break. Other sources (`FROM_HMODULE`), flags, `printf` forms or a null string argument fail with `ERROR_INVALID_PARAMETER`. System texts are Windows' English ones for a few common errors. Guesses: an id with no text gives `Error 0x%08X` where Windows fails with `ERROR_MR_MID_NOT_FOUND`, since a title logging it is better served by the number; a width other than 0 or `0xFF` does not wrap lines. `_ldsign` is `_dsign` (`long double` is `double` on this ABI): nonzero (`0x8000`) when the sign bit is set, as Microsoft Learn's floating-point primitives promise.

**Threads.** `spawn_title_thread_with` sends `DLL_THREAD_ATTACH` before and `DLL_THREAD_DETACH` after the start routine to every image registered with `register_thread_callbacks` (`run_entry` registers the main image). `CREATE_SUSPENDED` holds the thread at a gate (the thread reads its suspension count and marks itself running under one lock, so a `SuspendThread` while it starts either parks it at the gate or finds it running); once running, `SuspendThread` is `thread_suspend` on the Mach port, retried briefly until the thread is in title code (so it holds no host lock), and `GetThreadContext` is `thread_get_state` (x86 state under Rosetta works). Waits on several objects use one epoch counter that every signal bumps (it wakes sleepers only while a thread is in such a wait, so a signal with none makes no system call); wait-all takes under a lock and gives back what it took if it cannot take all. Critical sections, SRW locks and condition variables live in the title's own structures over `wait_on_address`. Not done: mutexes (`CreateMutexW`), waitable timers, APCs, `SetThreadContext`, thread priorities.

**Files.** `host_posix/files.rs` mirrors the calls `modules/files.rs` hands to the host's kernel32 on Windows, on `std::fs`: drives are mounted folders (`mount`, `mount_at`), a drive path is resolved under its folder (`..` stops at the root), other paths just get `/` for `\`. The Windows path is untouched. Persistent storage (`storage.rs`) mounts its folder through it on macOS. Synchronous reads, writes, seeks and `SetEndOfFile` serialize access to the shared file position on each handle. Overlapped reads and writes complete before returning and leave that position unchanged. `OPEN_ALWAYS` with `GENERIC_READ` can create a file or open an existing read-only file. Read-only handles from `OPEN_ALWAYS`, `CREATE_NEW` and `CREATE_ALWAYS` reject `WriteFile` and `SetEndOfFile` with `ERROR_ACCESS_DENIED`. `TRUNCATE_EXISTING` requires `GENERIC_WRITE` or `GENERIC_ALL`. A request with neither bit returns `ERROR_INVALID_PARAMETER` and preserves the file contents. A handle opened with `FILE_APPEND_DATA` and no other write access writes at the end of the file whatever the offset, as Windows does. The C runtime's `fopen`/`_wopen`/`_stat64` are in `host_posix/ucrt` (below). Not done: `MoveFileEx`, `GetDiskFreeSpace`, `CreateFile2`, file mappings, share modes. A nonzero-length overlapped read starting at or past EOF completes with zero bytes, records `STATUS_END_OF_FILE`, and signals its event if present. Both `ReadFile` and `GetOverlappedResult` report `ERROR_HANDLE_EOF`. Partial reads succeed with the bytes available, and synchronous EOF reads and zero-length requests succeed with zero bytes. `TRUNCATE_EXISTING` requires `GENERIC_WRITE` or `GENERIC_ALL`. A request with neither bit returns `ERROR_INVALID_PARAMETER` and preserves the file contents. A handle opened with `FILE_APPEND_DATA` and no other write access writes at the end of the file whatever the offset, as Windows does. The C runtime's `fopen`/`_wopen`/`_stat64` are in `host_posix/ucrt` (below). Not done: `MoveFileEx`, `GetDiskFreeSpace`, `CreateFile2`, file mappings, share modes.

**dstorage on files.** `open_for_reading` calls `host_posix::files::translate`. dstorage signals no Win32 events today (completion is the status array; the fence methods are not implemented), so nothing there needs `sync::signalled`; when fences are added, a host event set by them must be followed by `sync::signalled` so waits on several objects see it. Still open: `FileExt::read_at` on the worker pool, no `kernel_will_write` once the GPU shares memory, `mmap` paths through `victory-platform`.

**dstorage read errors.** A file read goes on through short reads and tries `EINTR` again, as `read_exact` does (`fill_at`; this process takes many signals), so a signal no longer fails a request. A failed request's log line (`dstorage: request failed`) gives the host's error with its `errno` and kind. Host errors reach the title as the Win32 codes Windows gives for them, the inverse of the UCRT's `_dosmaperr` table: `EBADF` is `ERROR_INVALID_HANDLE`, `EMFILE` and `ENFILE` `ERROR_TOO_MANY_OPEN_FILES`, `ENOMEM` `ERROR_NOT_ENOUGH_MEMORY`, `EINVAL` `ERROR_INVALID_PARAMETER`, `ENOSPC` `ERROR_DISK_FULL`, `ENOENT` and `EACCES` or `EPERM` as before, and `EIO` and the rest `ERROR_READ_FAULT`. Before, everything but the last two was `ERROR_READ_FAULT` and the log dropped the `errno`, so the 179 `hr=0x8007001e` failures before a crash on #110 could not be told apart.

**dstorage: a request that panics.** A panic while a worker ran a request (a bug of ours) killed that worker and left the read marked running for good, so every status entry behind it stayed pending and the title polled it forever (#446: `running 1`, no failure, 630,000 polls). The worker now catches it: the request fails with `E_FAIL`, which no other failure uses, its status entry completes, and the worker goes on. The panic hook still prints where, and the request's failure line says `panicked`. The pending warning (`a status entry is still pending`) now also lists the reads running longest: for how long, on which worker (`dstorage N`), and the file, offset and options. One that has run for seconds is a read that does not return, such as a stalled `pread`, not a panic.

## Running a title natively (`victory run` on macOS)

`victory run [--unimplemented trap|zero] [--strict] <exe>` maps the PE with `native::NativeImage`, registers its TLS, sets `runtime::set_main_image`/`set_image_path`, binds imports (unresolved ones get logging stubs that act on `UnimplementedPolicy` when *called*; loading never stops, and a per-DLL summary is printed), and stops. `--list-imports` also prints every import as `native (hle|host|title)` or `STUB`; `--execute` mounts `G:` (the title's folder) and `T:` (temp under the data dir), sets the title and console, and starts the main thread with `native::run_entry`. `--list-imports` and no-flag runs never execute title code. The host executable is linked with `-pagezero_size 0x1000` (`apps/victory/build.rs`): the default 4 GiB `__PAGEZERO` is the whole range 32-bit `XMemAlloc` results must come from. Not done: the title's own DLLs (`load_title_dlls` equivalent), the window, GPU and audio.

## Next steps, in order

1. Merging Wine's views for scatter maps. (`xmem` and `dstorage` are ported to macOS; a 32-bit `XMemAlloc` or `XMemVirtualAlloc` finds no address on macOS until the host executable is linked with a small `-pagezero_size`, since the default 4 GiB `__PAGEZERO` is the whole low range; and a committed page without access reports as reserved to `XMemVirtualQuery`.)
2. (done) Exceptions on macOS. Left: C++ exceptions (`__CxxFrameHandler`), a Mach exception port for host-code faults and debuggers, stack overflow.
3. (done) Thread notices, suspension, waits, locks. Left: mutexes, timers, `SetThreadContext`.
4. Files: `MoveFileEx`, disk space.
5. Move the remaining `cfg(windows)` HLE modules to compile on macOS with their Win32 calls behind `victory-platform`: `lifecycle` (window, `NSWindow`), `net`, `apu`/`audio` (CoreAudio), `media`.
6. Cheaper crossings: inline the TEB-only host calls (`GetLastError`, `TlsGetValue`, `GetCurrentThreadId`) in the stubs; batch crossings for hot calls.
7. Add `sig` to `HleExport`, generate bridge stubs from it (float arguments through the System V bridge, a recompiler-facing description).
8. Boot the real title loader path on macOS: `prepare`/`load_title_dlls` equivalents for the title's own DLLs, `runtime::set_main_image`, the `apps/victory` front end on macOS (`victory run --native`).
9. Metal backend against `PagePool`, and the recompiler against `NativeImage` and the bridge's register-file calling rule above.

### The C runtime (`host_posix/ucrt`)

`api-ms-win-crt-*.dll` and `ucrtbase.dll` resolve to Rust functions over libSystem, tried before kernel32's table. `msvcp140*` is not served by name: the title's own copy (C++ runtime, `__CxxFrameHandler`) is loaded from its folder. `vcruntime140`'s own copy is loaded the same way when it ships one; when it ships none, the host falls back to `vcruntime140`'s kernel-table functions (`__C_specific_handler`) and, since the ucrt serves it then, its memory and string functions (`memset`, `memcpy`, ...; #104) too. The HLE `exit` runs the `atexit`/`onexit` handlers and flushes streams before ending the process on this path (`abort`/`terminate` do not). A title linked against the dynamic UCRT needs nothing else of it. The rules that matter:

- `wchar_t` is two bytes: wide strings are UTF-16 and the host's `wcs*` is never called. Narrow strings are UTF-8; `mbstowcs` and `wcstombs` convert, and fail with `EILSEQ` on a bad sequence or a lone surrogate.
- The counted copies (`strncpy`, `strncat`, their `wcs` and `_s` forms) read no further than their count: a counted source need not hold a NUL within it, such as a fixed-size field. The `_s` forms also stop at the room left in the destination (that many units without a NUL is already `ERANGE`), and an error empties the whole destination, as the CRT does, so a failed `strcat_s` leaves no old string.
- `printf` and `scanf` are our own engine (`ucrt/format.rs`), not macOS's. `__stdio_common_v{s,sn,f}{w,}printf[_s]` and `...v{s,f}{w,}scanf` read the Windows `va_list` (a pointer to 8-byte slots, floats as doubles), honour the MSVC option bits (standard `snprintf` behaviour, legacy NUL termination, ISO wide specifiers) and the `_s` buffer rules, and format `%ls %hs %S %C %I64d %I32d %zu %p %a`, `inf`, `-nan(ind)` as the CRT does. A buffer too small is handled per mode, as the CRT's headers pick it: legacy NUL termination (`_vsnprintf`, `_vsnwprintf`) returns a text that fills the buffer whole without a NUL and cuts a longer one without a NUL (-1); no option (ISO `vswprintf`, `_vswprintf_c_l`) always ends a cut text in a NUL (-1). No buffer with a count of 0 returns the length in every mode, the sizing idiom.
- `long double` is a 64-bit `double` in the Windows x64 ABI, so the `l` math forms and `nexttoward`'s target are doubles (`nexttowardf` steps toward its double target, not one rounded to a float).
- `strtod` and its relatives scale a hexadecimal float with one `scalbn`, so what `%a` writes reads back exactly down to the subnormals (`0x1p-1074`), and a zero mantissa stays 0 whatever its exponent (`0x0p2000` was read as an infinity).
- A function with a `float` or `double` argument is `extern "win64"` and declared to the bridge (`declare_win64`) when looked up; everything else is `extern "system"`. `lldiv` returns through the hidden pointer Windows passes in `rcx`.
- Callbacks (`qsort`, `bsearch`, `_initterm`, `_execute_onexit_table`, `signal`/`raise`, the invalid-parameter handler) are title functions called with `call_win64`. `qsort` is a merge sort over a copy, so an inconsistent comparator cannot panic the host.
- `strtod`, `strtof`, their wide forms and `scanf`'s floats set `ERANGE` for an underflow to zero (nonzero digits read as 0, such as `1e-400`) as for an overflow, as Microsoft documents; zero digits and subnormals do not.
- `FILE*` is a leaked 16-byte block the title never reads; behind it is a stream shared with the descriptor `_fileno` returns, over `files::translate` paths (so `G:\` works). Reads are buffered, writes are not. Text mode drops `\r` before `\n` on reads and writes `\n` unchanged. `_filelength`, `_tell`, `_eof` and their 64-bit forms return -1 with `EBADF` for a descriptor that is not open, as Microsoft documents. `_read` of a descriptor not open for reading returns -1 with `EBADF`, as Microsoft documents, not the 0 of an end of file. A failed seek leaves the position alone and sets `errno` as Microsoft documents for `_lseek`: `EBADF` for a bad descriptor, `EINVAL` for a bad origin or a position before the start of the file (`fseek` too).
- `_findfirst*`, `_findnext*` and `_findclose` set the `errno` Microsoft documents: `EINVAL` for a null file specification or out structure and for a `_findnext` that fails for a reason other than no more files (such as a bad handle), `ENOENT` when nothing (more) matches and for any `_findclose` failure.
- `errno` is per thread (`_errno()`), with the Windows numbers (`EDOM` 33, `ERANGE` 34, `STRUNCATE` 80). The math functions set `EDOM` for a NaN from numbers and `ERANGE` for an infinity from finite ones. `remquo` stores the sign of `x / y` and the low three bits of the quotient's magnitude (taken from `|x| mod 8|y|`, so they hold for huge quotients too). The checked `float` wrappers (the `unary!`/`binary!` forms such as `expf`, `powf` and `fdimf`), `ldexpf`, `scalbnf`, `scalblnf` and `nextafterf` check the result after rounding it to a float, so a float overflow sets `ERANGE`; `fdim`, `ldexp`, `scalbn`, `scalbln`, `_scalb`, `nextafter` and `nexttoward` set it on overflow too. Underflow (a result rounded to zero or a subnormal) leaves `errno` alone, for all of them.
- `rand` is the CRT's linear generator, per thread, seed 1: `srand(1)` gives 41, 18467, 6334 as on Windows.
- `argv`, `argc`, the command line and the environment come from the host process, or from `victory_hle::posix::set_command_line` (call it before the title's start-up code runs).

Locale is "C" only (`setlocale` rejects anything else; `localeconv` is the C locale's). `vcruntime140*.dll` is served from the ucrt too when the title ships no DLL of that name, so its `memcpy`, `memset` and friends run (they came back as no-op stubs in a failed load, #104); what the ucrt has not still falls through to the host's kernel table (`__C_specific_handler` and the exception functions). A failed invalid-parameter check calls the title's handler if it set one and returns the error; it does not terminate. `_endthread(ex)` is not served (it needs an exit primitive in the loader's thread spawn); `_get_osfhandle`/`_open_osfhandle`, `_ecvt`/`_fcvt`/`_gcvt`, positional `%1$d` formats and the `_mbs*` multibyte-string family are not either. `ucrt::tests::every_ucrt_import_of_a_dry_run_is_served` checks a `--list-imports` output when `VICTORY_UCRT_IMPORTS` names it. The probe (`probe_ucrt` in `tests/fixtures/native-probe/probe.c`) links `ucrtbase.dll` and `api-ms-win-crt-math-l1-1-0.dll` and runs 17 checks under Rosetta.

## Descriptors changed after loading

A buffer or image descriptor whose dwords are not one load's consecutive dwords, though one of
them is loaded, was refused as "a descriptor changed after loading" (34 compute programs in the
story-load log of issue #123). The forms the translator reads stay as they were (a descriptor made
raw for byte accesses, `made_raw`). Any other is now refused naming the first dword that is not the
load's next one and what made it (`Tracer::changed`), after that text and a colon: "dword N is a
constant", "comes from another load or place in it", "masked or merged (s_and, s_or, s_bfi...)",
"added to (s_add, s_sub...)", "shifted, multiplied or extracted (s_lshl, s_mul, s_bfe...)",
"chosen by a select or a join", "is a program input" or "computed otherwise". Nothing new is
lowered: the next tester log tells which forms to lower (a V# base address moved by an offset in
dwords 0 and 1, the record count in dword 2, per the RDNA2 ISA's buffer resource layout).
One form is lowered: a buffer descriptor loaded whole except dword 1, which is the loaded dword 1
ANDed with a constant that clears the whole stride and nothing else (bits 16-29 cleared; the base
address bits 0-15 and the swizzle bits 30-31 kept; a partial clear may leave a stride, so it stays
refused), as in a real run's `s_and_b32` with 0xc000ffff, for a buffer access that
is not typed (`Tracer::stride_cleared`). With stride 0 the address is the base plus the offsets,
index × stride adding nothing (RDNA2 ISA 8.1.5): the access reads the loaded view raw and drops its
index (`Resources::unstrided`). Guess: the bounds stay the host view's size, which is the console's
when the title's V# checks raw bounds in bytes (OOB_SELECT 3 without swizzle: offset + payload >
num_records, in bytes with stride 0, ISA tables 33 and 35); OOB_SELECT 0 would put every access out
of range, and OOB_SELECT 1 would check the index against num_records on the console, a check the
dropped index no longer makes here. Typed accesses and other masks stay refused.
`addr_tests::a_descriptor_with_its_stride_cleared_reads_the_view_raw_on_the_gpu` (`victory-gpu`)
reads a structured view (16-byte elements) by index and offset on Metal: each lane gets dword
`lane`, not `lane × 4 + lane`.
`pipeline::changed_descriptor_tests` (`victory-gpu`) checks the refusal on the native host's own
path: the container made from the title's pieces, the host's options.
A mask or merge by a scalar ALU instruction names it and its constant operands (for a 64-bit one,
the half the dword is), for example "dword 1 masked or merged (s_and_b32 with 0x3fffffff)", or
"with computed values" when none is constant: a real run's 78 refusals at dword 1 (base address
bits 47:32, stride, swizzle in a buffer V#, RDNA2 ISA 8.1.5) need the exact form. These texts are
made at run time; refusals are `&'static str`, so each distinct one is kept for the program's life
(`resource::interned`).

Three forms, grouped from the game's dumped containers (an HDR-lighting run and a prologue
run):

* **"dword 0 computed otherwise" was no descriptor edit** (461 dumped containers, all the guessed
  pixel shaders of the HDR lighting chain). They are wave32 programs (`s_and_saveexec_b32`,
  `exec_lo`, `vcc_hi` as a spare SGPR) that also move the VCC pair as a 64-bit SGPR pair
  (`s_mov_b64 vcc, s[82:83]`). The wave-size inference took that move as a sure wave64 sign, so
  the program was built as wave64, a `v_cmp_* s[15:16]` wrote a 64-bit lane mask over s16, and the
  descriptor in `s[16:19]` read the mask. A 64-bit SOP naming VCC is now a weak wave64 sign
  (`graphics::infer_wave64`; one naming EXEC stays a strong one); with a wave32-only instruction
  the program is wave32. Guess: a wave64 program never uses the wave32-only instructions.
* **A descriptor made raw before a typed load that names its own format**
  (`tbuffer_load_format_*`, 961 dumped compute containers, "dword 1 masked or merged (s_and_b32 with
  0xc000ffff)"): the same made-raw words as above, read by bytes. That load is lowered as a format
  read of the raw view by bytes anyway, so the loaded view serves it. `buffer_load_format_*`, which
  reads the view's elements in the descriptor's format, stays refused: the cleared stride would
  change which element an offset names.
* The third form, a dword swapped into another register by three `s_xor` (about 150 of each
  dump), is lowered on main by `Tracer::xor_undone` (below).

## Known limits of this slice

- Only x86-64 hosts run title code; `native::image` also builds and tests on arm64.
- `host_posix` (kernel32 side) is a few dozen functions, enough for the probe, not a title; the C runtime is complete enough for a title that links it dynamically.
- `VirtualQuery` reports as `AllocationBase` the image or the region of ours (`VirtualAlloc`, `XMemVirtualAlloc`) holding the address, as `XMemVirtualQuery` does; only other memory gets the Mach region's base, which is where a run of one protection starts.
- `VirtualAlloc` reserves 64 KiB granules at 64 KiB boundaries (also for `MEM_COMMIT` alone with no address, as Windows does); `VirtualFree(MEM_RELEASE)` takes a base from `VirtualAlloc` only.
- `VirtualFree(MEM_DECOMMIT)` decommits the pages holding any byte of the range, and with size 0 the rest of the region (all of it from the base), as Windows does. A range that is not inside one region `VirtualAlloc` or `XMemVirtualAlloc` made fails with `ERROR_INVALID_ADDRESS`: it used to decommit whatever the host had there, and size 0 decommitted nothing.
- `VirtualFree(MEM_RELEASE)` of `XMemVirtualAlloc` memory, or of a range `XMemMapPhysicalPages` mapped into, gives its physical-page views back too (`xmem_posix::forget_physical`, as `XMemFreeDefault` does). It used to give back only the address space, so the freed pool stayed in the GPU's pool table and the aliases at an address the next allocation was given: two memories at one title address (issue #15).
- `VirtualFree(MEM_DECOMMIT)` over physical-page views (`XMemVirtualAlloc`'s pool backing, `XMemMapPhysicalPages`) keeps the views and makes them no access, instead of decommitting them (`xmem_physical::decommit`); the rest of the range is decommitted as before. Decommitting put anonymous pages in place of the pool's while the views and the GPU's pool table still showed the pool, so after a recommit the title wrote one memory and the GPU and aliases read another (issue #15). Windows only promises that a recommitted page reads zeros, so a page is zeroed when it is `XMemVirtualAlloc`'s pool backing and no other address shows it: no one else can read it. Other pages keep their bytes, since a page shown at other addresses (aliases, `map_alias`) is still read there, and pages `XMemAllocatePhysicalPages` made outlive their mappings (the title may map them again). Guess: the console keeps those pages' contents too; what it does is unknown, and `VICTORY_TRACE_OWNERS` names such a decommit. Zeroing touches every page it zeroes, also those never written.
- File calls (`CreateFileW` and the rest, `host_posix::files::win32_error`) report host errors as Windows does, from one table shared with other callers (`win32_errors::code`, the UCRT's `_dosmaperr` read backwards): `EMFILE` and `ENFILE` are `ERROR_TOO_MANY_OPEN_FILES`, `EBADF` `ERROR_INVALID_HANDLE`, `ENOMEM` `ERROR_NOT_ENOUGH_MEMORY`, `EXDEV` `ERROR_NOT_SAME_DEVICE`, `EINVAL` `ERROR_INVALID_PARAMETER`, `ENOSPC` `ERROR_DISK_FULL`, and as before `ENOENT` (`ERROR_PATH_NOT_FOUND` when the parent folder is missing too), `EACCES`, `EEXIST` and `ENOTEMPTY`. Any other host error is still `ERROR_ACCESS_DENIED`; those above used to be too.
- `FindFirstFile*` and `_findfirst*` match a pattern as Windows matches long names: it is first rewritten as kernel32 does (trailing dots and spaces dropped; a `.` before `*` or `?` may match the end of the name; every `?` matches one character, or none at a `.` or the end; a `*` before dropped dots stops at the name's last `.`), so `*.*` lists every file, `name.*` finds `name` too, and `*.` lists names without an extension. `<`, `>` and `"` in a pattern are those DOS wildcards. Checked against the long-name results of Wine's `test_FindFirstFile_wildcards` table, which runs on Windows too: the only differences are names Windows also matches by their 8.3 short names, which the host has none of.
- TLS images must be registered before the threads that use them; thread notices go to every registered image on every title thread.
- A `PagePool::map` over an existing mapping replaces it silently on macOS.
- `XMemMapPhysicalPages`, its scatter form and the GPU's `map_alias` map only over a region `VirtualAlloc` or `XMemVirtualAlloc` made, over views of ours, or over free address space (`xmem_physical::may_map`). Anything else there (the host's heap, a library, a stack) was replaced silently by the `VM_FLAGS_OVERWRITE` mapping; now the call fails, with one warning per run.
- The relocated-image test picks a free address and maps there a moment later; another thread could take it in between (it has not).
- The probe's `.tls` handling is hand-written (`_tls_used`, `_tls_start`, `_tls_end`), since it links no CRT. A real MinGW or MSVC title brings its own.

## Constant operands of packed 16-bit instructions

`v_pk_fmac_f16` (VOP2, no `op_sel`) with a constant source was refused ("a constant operand of v_pk_fmac_f16"). It now reads the constant as the 32-bit value its two halves come from, as the VOP3P path (`packed_src`) already did: an inline float constant is its f16 in the low half and 0 in the high one, an integer inline constant its sign-extended 32 bits, a literal its own two halves. Source: LLVM's assembler, not AMD's ISA text, which does not say: `llvm-mc -mcpu=gfx1030` (LLVM 23) encodes `0x3c00` as the inline constant `1.0` but needs a literal for `0x3c003c00`, and `0xffffffff` as `-1` but `0xffff` as a literal. The Windows GPU test `packed_fmac_reads_constant_halves` checks the translation on the host, not the console's result.

## Root signatures without a host `d3d12.dll`

`D3D12SerializeRootSignature`, its versioned form and `D3D12CreateRootSignatureDeserializer` call the host's `d3d12.dll` when there is one (Windows). On macOS `victory-gpu/src/rootser.rs` does both in Rust: it writes `RTS0` blobs (versions 1.0 and 1.1) and reads them back, bare or as the `RTS0` part of a DXBC container, into an `ID3D12RootSignatureDeserializer` whose description lives as long as the object. A malformed blob (truncated, an offset or count outside the blob, more than 4096 parameters or 2048 static samplers, a version other than 1 or 2, a parameter type above 4) gives `E_INVALIDARG` and no object. The AMD FidelityFX upscaler deserializes its root signatures at the first world frame (29 calls in testers' logs, which used to fail with `E_NOTIMPL`).

Guess: a 1.1 blob is returned as the 1.0 description, its range and root descriptor flags dropped, which is believed to be what Microsoft's 1.0 deserializer does. The Windows test `we_read_the_hosts_blobs_as_it_does` has Microsoft's serializer write 1.0 and 1.1 blobs, compares Microsoft's reader and ours on them, and settles it. Microsoft's blobs are DXBC containers with an `RTS0` part, which ours reads by the same path; our serializer writes a bare `RTS0`, which only our reader is given. The container parse rules (header fields, declared total, part bounds, duplicate fourccs) are pinned by `dxbc::tests` in `victory-shader`.

Further forms are taken at a join of several edges (27 November; met in the title's compute passes around its HDR scene colour, 1280x720, and its shadow pass). The console compiler reuses mask registers for descriptors and constants on paths the lanes leave by, so a join often holds data on an edge whose lanes never read it. `Lower::unneeded_edges` finds those (join, edge) pairs as a greatest fixpoint, once per program: every instruction reading the join is an AND or NAND with EXEC (or an `s_orn2` by EXEC) in the join's block with no lane of the edge in that EXEC as the edge brings it (their bits of the result are 0, or 1, whatever the join holds), and every later join taking it is on an edge those lanes do not take from the block, or is in the set itself (a nested if's else part writes the register again before any read; a loop passes it round), propagated backward by a dependency worklist with memoized `(block, pred, succ)` reachability so deep SGPR phi chains in large pixel programs do not re-evaluate `bools.meet` quadratically (`io::PrimMaskUses` likewise indexes SSA uses once across entry SGPR checks). Such an edge brings any bit. A first version searched this recursively to a fixed depth, which went exponential (9 s to minutes a program, time that feeds the watchdog); the fixpoint takes well under a second. A join argument no mask tracks but the structure knows as a lane function without opaque or quad atoms (a constant moved before the edge, `s_cselect` of -1 and 0 by SCC, a loop join that resolved) is each lane's bit of that function, unless another edge of the join brings a mask that may differ from it in a lane of this edge (`Lower::mask_differs_on_edge`): the console wave runs every path some lane takes, so where that edge's block ran the register holds its mask for the skipping lanes too (a constant 5 or 0 on the skip edge of an if whose body copies the saved EXEC: those lanes read 1 on the console; a back edge, from a block the join dominates, is left out, as its block runs after those lanes have gone on). Where the skip edge brings a join made in its own block (an if's then part writes the register and this edge skips the else part), that join is an atom the structure knows nothing of, so where the atom alone does not show the two agree, each edge into that block is weighed for its own lanes: the then lanes against what the then part wrote, the others against what they brought, and lanes brought a value not known differ wherever there are any. Without this the check refused 104 pixel programs whose then part writes -1 and whose else part sets the bits of the lanes outside it (`s_orn2` by EXEC), which read 1 either way (`lower::tests::a_then_parts_constant_on_the_else_skip_edge_is_weighed_for_its_own_lanes`, with the refusal of 5 against the saved EXEC beside it). Known gap: the older rule for a constant of every lane or none on the host's lanes (`s_mov_b64 s, -1`) has no such check, so a constant 0 there is still taken as the skipping lanes' bit (the ignored test `lower::tests::a_skip_edge_constant_of_no_lane_is_not_the_bit_either`). The check was tried on it and taken off: it refused pixel programs translated rightly for long (a loop with a per-lane break whose mask is only ORed with EXEC at the counter's exit, as `pixel_0313649a` at 0x5b8, where the lanes that broke early are in no such EXEC), which the structure cannot prove without knowing a loop's passes. The first version lacked this check and translated that case wrongly, which the Windows-only `synthetic_tests::a_compare_mask_joined_with_data_on_the_skip_edge_is_0_there` caught in CI; `lower::tests::a_skip_edge_constant_is_not_the_bit_where_the_arm_keeps_the_skipping_lanes` is the same case on every host, inside a uniform loop's body besides. With these the HDR pass (`5f8b2e3b`), the small pass beside it, the two indirect passes and the shadow pass's wave32 program translate offline; the shadow pass's wave64 program stops at LDS in a split wave instead. A run on 27 November with the first rules had the HDR target go from 8 draws a frame and black to about 60 draws, lit over 0.2 to 0.4% of the image (max up to 5,800): still dim, as the G-buffer before it is mostly black and 240-odd forward draws into it are refused. The rules were found with an adviser's study of those programs. Tests (`victory-gpu`, Metal), in `split_wave_tests`: the positives `data_joined_into_a_mask_seen_only_anded_off_at_a_later_join_is_not_needed`, `data_joined_into_a_mask_whose_lanes_write_it_again_in_an_else_is_not_needed`, `a_mask_join_read_by_two_ands_with_execs_its_skipping_lanes_are_not_in_is_theirs_at_zero`, `a_mask_a_uniform_loop_carries_round_anded_off_is_not_needed`, `data_joined_with_a_mask_nanded_with_exec_is_set_for_lanes_outside_it`, `a_mask_selected_by_scc_is_scc_for_every_lane`, `a_mask_selected_by_scc_joined_with_data_nanded_with_exec_is_each_lanes_bit`, `a_mask_of_the_lanes_leaving_a_loop_by_a_uniform_exit_holds_them`, `a_mask_moved_to_every_lane_before_a_branch_to_a_join_holds_their_lanes`, `a_mask_anded_with_an_exec_its_skipping_lanes_are_not_in_is_theirs_at_zero`; and negatives that must stay refused (reads by `s_or` or `s_xor` with EXEC, a select of an address by SCC).

The G-buffer's six 32-lane compute programs (`4359f972`, `d8ff071a`, `e456bd43`, `3a137e94`, `5e820fc2`, `c56c4093`; 27 November) stopped at the head of one waterfall loop over descriptors, at about 0x1e4, with the same refusal. Two things the structure did not know caused it. (1) A 32-lane program makes two masks at once with `s_mov_b64 s[10:11], 0` or `s_bfm_b64 s[10:11], 32, 32` (none, and every lane). These are now constants for each half (`const32`), and a 32-lane value that a lane-width operation does not make falls through to that check. (2) VCC holds a mask from before the loop, and the loop copies it to another SGPR and back inside an if. At the loop head, every edge brings either VCC, a copy of it, or a join of those. `Lanes::unchanged` (`structure.rs`) follows that web of joins and `s_mov` copies (at most 64 values), and when it ends in one value, the join is that value. This is plain SSA equality: `s_mov` ignores EXEC, so lanes need no reasoning. With both, all six translate offline. Over the 1,756 refused compute programs, 51 more translate (347 to 398) and none regress. Tests (`victory-gpu`, Metal), in `split_wave_tests`: `a_mask_a_32_lane_wave_starts_as_a_pairs_constant_holds_the_lanes_ored_in` (both constants), `a_mask_a_divergent_loop_copies_away_and_back_is_the_mask_it_entered_with`, and the negative `a_mask_a_divergent_loop_replaces_is_not_taken_as_the_one_it_entered_with`. In that negative, the copy back is of another mask: it stays refused, or runs right.

Pixel, vertex and mesh programs (`MaskData::Host`, `MaskData::None`, #444) also reach joins of tracked and untracked lane masks ("a lane-mask join of an untracked mask: data, on the host's lanes") when a host-wave waterfall loop peels active lanes with `s_bitset0(mask, s_ff1(mask))`, when a uniform `SCC` branch (`Lower::host_uniform_join`: no two lanes at the join with equal `Atom::Uniform` values take different incoming edges) joins a `v_cmp` mask with a 1-bit scalar broadcast (`s_bfe_i32` / `s_bfe_i64` of width 1, `s_mul_i32` by `-1`, or `s_bitreplicate_b64_b32` of a quad-invariant pattern; `s_bfe_i64` is also lowered in `Lower::sop`), or when an `s_cbranch_execz` skip edge brings stale SGPR data into a join whose reads under the narrowed `EXEC` are only `v_cndmask_b32`, `s_nor_*`, `s_orn2_*`/`s_andn2_*` with `EXEC` in either source position, or `s_*_{saveexec,wrexec}_*` (`Lower::unneeded_edges`). Those host-wave-consistent mask joins now lower through `Lower::host_number` (or uniform loop joins in mesh programs), while per-lane divergent jump arms and reads after restoring `EXEC` stay refused (`gfx_refusal_tests::host_lanes_waterfall_and_bfe_mask_joins_translate_while_divergent_jump_arms_stay_refused`, `gfx_refusal_tests::exec_skip_joins_read_only_by_v_cndmask_or_saveexec_translate_while_restored_exec_stays_refused`, `scaled_vertex_tests::pixel_waterfall_and_exec_skip_mask_joins_run_on_the_gpu`).

## Lane masks holding lanes elsewhere, read as data

A lane mask read as a number is the ballot of its lanes' bits where it is written; a mask that also holds lanes not running there (a complement, a copy made where EXEC is not known) is instead the scalar operation that writes it, applied to its operands' numbers (`Lower::mask_number`). Where that is not possible the refusal now says why: "a lane mask holding lanes elsewhere read as data: " then "in a mesh, hull or geometry program" (any stage but compute, pixel and vertex), "a program input", "not written by a scalar ALU instruction", "written by a scalar instruction of the other width" (a `_b32` operation in a wave64 program, such as `s_and_saveexec_b32`), "the EXEC a saveexec keeps, or a mask written with EXEC", "shifted on the host's lanes", "an operand no SGPR or constant gives" or "a scalar operation not modelled". The story-load log of issue #110 (Series S) has three compute programs refused with the old, single message; the next log says which of these they are. Of the forms tried by hand in a single-block wave64 compute program (`s_and_saveexec_b64`, `s_orn1_saveexec_b64`, `s_brev_b64`, `s_wqm_b64`, `s_cselect_b32`, `s_mov_b32` and `s_not_b32` of `vcc_lo`), only `s_and_saveexec_b32` reached this refusal when `EXEC` on entry covered every lane (`st.active` held the mask, and `s_wqm_b64` hit the `Atom::Quad => true` derivative shortcut); once written under a narrowed `EXEC` (`!st.active.contains(&lo)`), `s_*_saveexec`, `s_*_wrexec`, `s_brev_*`, and `s_wqm_*` entered `Lower::mask_number` and were refused.

`Lower::mask_number` now models those non-active compute forms (`MaskData::Console`, `#258`): `s_*_saveexec` (saved incoming `EXEC` in `sdst`, combined mask in `EXEC`), `s_*_wrexec` (including `andn1` and `orn1`), `s_bitset0`/`s_bitset1`, `s_bfm`, `s_brev`, `s_quadmask`, and `s_wqm` (`Lower::wqm_word`, also supported in `Lower::salu` on plain scalar data, with `Lower::mask_dword` routing `Atom::Quad`-bearing masks through `mask_number` so `s_wqm` read as data returns the quad-expanded mask rather than all-1s); pixel and vertex programs (`MaskData::Host`) continue to refuse them (`emit::mask_tests::wqm_bitset_bfm_brev_quadmask_and_saveexec_masks_lower_as_data`, `emit::mask_tests::pixel_and_other_width_mask_number_negatives_stay_refused`, `split_wave_tests::mask_number_bfm_brev_bitset_wqm_saveexec_and_wrexec_run_on_the_gpu`).

"A program input" was also what a loop's join gave, as the join has no defining instruction: a structurized loop keeps the lanes still looping in an SGPR beside EXEC (a copy of EXEC before the loop, `s_andn2_b64 s, s, exec` and its SCC for "does any lane loop on?" at the head, `s_andn2_wrexec_b64 s, s` at the back edge, which writes the same result to both). Where the structuriser could not prove that every lane arriving at the head has its bit set (an outer loop with lanes that broke out makes the arrivals unprovable), the head's SCC was a number of that join and was refused. That join is EXEC at the head: on every edge it takes EXEC's own incoming value (a copy, or the same `_wrexec` result), so it now counts as the head's EXEC mask and a ballot there gives it (`structure::Lanes::exec_copies_at_joins`). Found on the world's lighting compute `9e5a12054881a74d` (#258), the only writer of a 1280x720 R11G11B10 target the host otherwise never wrote; that program then stops at the next refusal, the lanes that broke out of a loop read back through copies ("a lane-mask join of an untracked mask: data whose high dword is not known"). Of 4,129 refused containers dumped at boot (27 November, Series S), the 15 refused as "a program input" are all such joins; only that compute one changes. Test: `mask_tests::a_loop_register_that_is_exec_on_every_edge_is_exec_at_the_head` (two nested loops of this shape; the inner loop's register was not the head's EXEC mask before).

That program's next refusal was a join, not the lanes that broke out: after a loop that an EXEC skip (`s_cbranch_execz`, `s_cmp_eq_u64 exec, 0` and `s_cbranch_scc1` once lockstep rewrites it) can jump over, an SGPR that holds the loop's mask on one edge and leftover data on the skip's (descriptor dwords, the high one with no value) is read only ANDed with EXEC. On the skip's edge that EXEC is the one the skip found empty, so the AND keeps no lane whatever the SGPR holds: the edge is not needed (`Lower::unneeded_edges` now knows that edge, where the lane algebra could not prove it), and a join that lockstep takes as a number no longer asks for that edge's dwords first. Measured offline (27 November) on the 4,129 refused containers of a boot run: with both changes 28 compute programs translate (`9e5a12054881a74d`, `2fcb1ef0e54c7df4`, an HDR writer, and `113a4779d954d6d2`, `a81f1b5bb0d7ba01`, `dd1d8e07445421e6` among them), 2 more stop at a later refusal, nothing else changes; Metal made the compute pipelines of 21 of the 28 (not run) and the host refused the other 7 as "needs view addresses or write marks". Test: `gfx_refusal_tests::a_join_read_only_with_exec_needs_nothing_from_an_exec_skip` (refused before as "data whose high dword is not known"). The rule also follows the value through one unconditional relay: a join that is not read in its own block but passed unchanged by a single jump into the next block's phi, and read there only ANDed with an EXEC that the skip found empty (a compute program, `d3ff71633430b06d`, was refused as "a lane-mask join of an untracked mask" for want of that). Only one hop and only reads in the relayed-to block count. Tests: `gfx_refusal_tests::a_join_relayed_by_a_jump_and_read_only_with_exec_needs_nothing_from_an_exec_skip` (refused before), the two that stay refused, `a_relay_block_that_rewrites_exec_still_needs_the_data` and `a_wave64_relay_skip_on_exec_lo_alone_does_not_make_an_edge_unneeded`, and on Metal `split_wave_tests::a_mask_relayed_by_a_jump_and_read_only_with_exec_is_its_lanes_in_lockstep`.

A boolean the console compiler carries in a lane mask is merged under an EXEC as `s_andn2_b64 t, old, exec` then `s_or_b64 d, t, vcc`, with `vcc` a `v_cmp` under that EXEC. Lanes outside that EXEC keep their bit of `old`, since a VALU compare writes 0 for lanes outside EXEC (ISA behaviour, not a guess). At a per-lane join, `Lower::mask_differs_on_edge` used to count such a merge on another edge as a mask that may differ from what the skip edge brings, so the join was refused. Now `Lower::merge_keeps_edge` leaves that edge out when `old`, followed through copies and through joins that the wave enters from the skip edge's block by one edge only, is the value the skip edge brings, and that value is not made again on the way. The skipping lanes are outside the merge's EXEC, so they read their bit of `old`. Found on the world G-buffer mesh program `b94321581f232286` (126 of 135 G-buffer mesh draws dropped without a pipeline in one traced world frame, about 43 a world frame in the 202 s windowed run), refused at 0x4b50 as "a lane-mask join of an untracked mask: a value the translation could not make". It was refused at its loop's mask `s[64:65]`, where `old` is `s[100:101]`: a copy of the mask where the if runs, and stale where a uniform branch skips the if. Corpus sweep (21,600 shaders, 28 November): 24 vertex/mesh programs newly translate, none changes, none regresses. Tests: `mask_tests::a_mask_merged_under_exec_keeps_the_old_bits_of_the_lanes_that_skip` (refused without the rule) and `a_merge_of_another_mask_is_no_merge_of_the_old_one` (the merge reads the loop's EXEC copy instead of the old mask, and stays refused).

SGPRs a mesh program reads before writing. A mesh program (the NGG stage, merged ES and GS) has eight system SGPRs, then user SGPRs from s8. Guess: the console allows no more than the PC part's 32 user SGPRs (`SPI_SHADER_USER_DATA_GS_0..31`), so s40 and up hold what the last wave left. The title's mesh programs then read these registers as zero, like the SGPRs above a compute program's initialized ones (`io::Io::initialized_sgprs` is 40 for `StageIo::Ms`). The world's mesh programs read them only on paths that an empty EXEC takes. For example, `3a0627643418e45d` exports `s49` and `s50` after an EXEC skip over the load that sets them, and the export's EXEC is then empty too. It was refused as "a hardware SGPR input", the largest graphics cause in the 202 s windowed run's world frames (about 48 draws a frame). Corpus sweep (28 November): 66 vertex/mesh programs newly translate (every vertex refusal of this kind), none changes, none regresses. The registers read as zero are s44 to s103. Test: `mask_tests::a_mesh_program_reads_sgprs_past_its_user_data_as_zero` (s49 reads zero; s39, which may be user data, stays refused).

## Shader and pipeline cache on disk (native path)

On by default; `VICTORY_NO_SHADER_CACHE=1` turns it off (an empty value or `0` leaves it on). Everything lives under the cache folder (`cache_subdir("native-shaders")`, for example `~/.cache/victory/native-shaders/<translator>/`), never in the repo, and is never sent anywhere. Three layers, each written to a temporary name and renamed:

- **Translations** (`translated/`, `victory_gpu::shader_cache::native_shader`): the `HostShader` of a console container, including `table_entries` and `splits`, keyed by the container's bytes, the translation `Options` (rectangle lists, extra and copied parameters), and the build key (`victory_shader::SOURCE_HASH`: the translator's sources, manifest and build script, the compiler's version and the `Cargo.lock` entries of the packages the translator depends on, not the whole lock file, which made every dependency change anywhere in the workspace a cold cache, #334; the text of `shader_cache.rs` which defines the encoding, the loop limit, and the translator's environment switches that are set, `victory_shader::emit::TRANSLATION_SWITCHES`: `VICTORY_DEBUG_*` and `VICTORY_NO_LOCKSTEP`). Before the switches were in the key, a debug switch did nothing on a warm cache, and a translation made with one was served to later runs without it. The folder is named by the start of the build key, so a changed translator reads nothing old and old folders can be deleted whole. It is the same store and encoding as the Wine path's (`use_shader_cache`), in its own folder; the encoding now carries `table_entries` and `splits` too. A refusal is stored with its reason.
- **Libraries** (`metal/`, `victory_metal::disk`): the converter's metallib and shader stage, keyed by the DXIL, the root layout, the entry name, the format and the converter itself (its path, size and modification time). Each file has a magic and a checksum; a damaged file is a miss and is converted again.
- **Which converter.** At start-up the log names the converter it loaded (`metal: shader converter <path> <size> <mtime> (from VICTORY_MSC_DYLIB | the installed default)`, `msc::load_note`) and warns when it is not `/usr/local/lib/libmetalirconverter.dylib`. A tester's run with the copy bundled with Unreal Engine 5.6 (strings say `D3DRendererMetal-30.2`) drew the loading screen's panels but no logo or art, with no refusal or GPU error; Apple's 4.0 beta 3 package drew it (#295). The cause is the converter's generation, not who packaged it. Before 3.0, Apple's converter takes every 1D and 2D texture as an array type (its manual, "Texture arrays"), and 3.0 made plain types the default (its changelog: "Default support for non-array texture types"). The host binds a 2D texture as a plain 2D view, which is what 3.0 and later expect. Through Apple's 1.1 and 2.1, a compute shader's writes to such a texture are dropped and the texture stays zero, with no error: `a_texture_compute_writes_is_copied_back_into_title_memory` fails on 1.1 and 2.1 and passes on 3.0 and 4.0 beta 3 (the rest of the victory-gpu suite, 346 tests, passes on all four). With the views made as 2D arrays it passes on 2.1 and fails on 3.0. Unreal's copy is `D3DRendererMetal-30.2`, older than Apple's 2.1 (`31.2`; 1.1 is `20`, 3.0 is `32.47`), so it is of the generation before 3.0. `Msc::open` now refuses a converter older than 3.0, told by an export that 3.0 added (`IRCompilerSetFunctionConstantResourceSpace`, present in 3.0 and 4.0 beta 3, missing from 1.0, 1.1 and 2.1). The log says why (`metal: no shader converter: ... older than 3.0`), and `native-setup.sh` warns about one. Making array views for an older converter instead is possible but not done: every 2D view and directly bound texture would need the other type, for a converter Apple has replaced. No version is logged because the library gives none: its Mach-O current version is 0.0.0, and the C API (`metal_irconverter.h`) has no version call. Because the library cache's keys hold the converter's path, size and modification time, two converters never share cached metallibs. Tests: `msc::tests`.

Missing the converter is now a fast, loud failure instead of three cryptic texture-test panics: `test-native.sh` and `verify.sh` stop before cargo runs with the download instructions (#379). Pointing `VICTORY_MSC_DYLIB` at a converter bundled with another tool is not a substitute either: GPTK 4.0 beta 3's D3DMetal ships a `libmetalirconverter.dylib` whose load turns the victory-gpu suite from 3 cryptic failures into 129 (`shader_tests` included) - its generation differs from Apple's standalone package, and the standalone download (free with an Apple ID, https://developer.apple.com/metal/shader-converter/) is the real prerequisite (#379).
- **Bundle identifier**: `victory` embeds an `Info.plist` with `io.github.deya012.victory.<arm64|x86_64>` (`apps/victory/build.rs`), and the tests of `victory-metal` and `victory-gpu` one with `io.github.deya012.victory.tests.<arch>`. macOS keeps Metal's caches under the identifier's folder in `getconf DARWIN_USER_CACHE_DIR`; a process without one shares a folder with every other, and a probe showed that the arm64 and x86-64 processes of one identifier empty each other's cached pipelines (a 1 ms lookup became a 240 ms compile). The first run after a change of identifier is cold.
- **Pipeline states** (`metal/pipelines-<gpu>-<arch>-<secs>-<pid>-<n>.metalarchive`, `victory_metal::archive`, ported from BareMetalVI): a few `MTLBinaryArchive` files a run, each written once. Metal loses pipelines of an archive that is added to after it was written and then written again (2 of 16 kept in `converted_pipelines_saved_one_at_a_time_are_all_kept` with the earlier single file), so a file is never rewritten. A run loads the files its caps keep (64 small files, 2 GiB) and looks a pipeline up in all of them with `FailOnBinaryArchiveMiss`; a miss is compiled as before and queued. A `pipeline-archive` thread adds what is queued and writes an archive after 128 pipelines or 60 s, outside the locks of lookups and compiles; the rest is written at exit. A file Metal refuses is set aside as `.refused` (the last one only, with a log line). Limits: a run killed outright loses what it added since its last write; Metal leaves a `gpuarchiver-` folder in the user's cache folder for each write and deletes none: they are left alone, and writes are few. `VICTORY_TRACE_ARCHIVE=1` logs the rounds and the lookups found and not; `VICTORY_NO_PIPELINE_ARCHIVE=1` turns the archives off.
- **Pipelines off the frame** (`Metal::create_compute_pipeline_within`, `create_render_pipeline_within`, `metal::within`, `Title::compile_wait`): a cold first world frame made about 210 compute pipelines one after another on the render thread, 97 s of Metal compiles and 10 s of library conversions in a 122 s pause; with only those moved off it, the same frame still ran into the title's 30 s watchdog on the library conversions and compiles of some 800 render and mesh pipelines. Every compute, render and mesh pipeline is now converted and compiled on a `pipeline-compile` thread (as many as cores, taking the pipeline asked for last first: that is the one a frame may be waiting for), and the device has `shouldMaximizeConcurrentCompilation` on. The frame that first asks for a pipeline waits for it only while it has budget left (`prewarm::FrameBudget`, the 10 s of the translations above); past it, it waits 20 ms a pipeline, which is enough for one the disk cache and the archive hold, so a warm frame that outlasts its budget still puts none off, until one is not made in that time; then not at all (`glue::compile_wait`; 20 ms each for 800 would be 16 s, and a fixed 2 s of them made each later cold frame 12 s instead of 10). A guessed pipeline is logged (`guessed pipeline`) once it is made, not at each draw that asks for it meanwhile. Past that the draw or dispatch is dropped that time, nothing is cached (`ShaderStats::put_off`), and a later one picks the pipeline up once it is made, without waiting (a first version waited again inside each later frame's budget, and the frames after the first stalled 10 s each in turn); the ones put off compile side by side meanwhile. The log says `pipelines put off for their compiles so far put_off=<n>` at each power of two. As with translations this is a host policy, not console behaviour: a pass the title runs once in such a frame stays undone. The 10 s compile deadline and crash memory of render pipelines cover compute and mesh pipelines too (#243); the deadline is 60 s now that compiles run side by side off the frame (a cold world frame's took up to 15 s each), and the slow-compile and at-submission archive writes of #243 are the `pipeline-archive` thread's. Tests: `metal::tests::a_pipeline_still_compiling_is_picked_up_later`, `shader_tests::a_compute_pipeline_put_off_is_made_by_a_later_use`, `shader_tests::render_pipelines_come_from_the_translated_shaders_and_the_streams_state`.
- **Old builds** are deleted: each run stamps its build folder (`last-used`), and a background thread at start-up deletes all but the three used last, its own always kept, and never one stamped within the hour (both `game-run.sh` slots share one cache folder, so another run may still be using it) (`shader_cache::prune`; each is about 400 MB). Only folders named by 16 hex digits are touched. The Wine path's folders are not pruned, since asking Wine for file times has hung its workers (#50). Test: `shader_cache::tests::old_build_folders_are_pruned`.
- **Reading the log.** The `native shader translation ms=.. hit=..` and `metal: library conversion .. ms (.. from the disk cache: ..)` lines are written only for work of 20 ms or more, which a hit never takes, so every such line says `hit=false`, even when nearly everything hits. That is what made a tester's warm runs look as if they missed everything. `VICTORY_TRACE_SHADER_CACHE=1` adds a `native shader cache so far` line to each frame log (every 64 frames), with `shaders_cached` and `shaders_translated` (translations from the cache and made, `shader_cache::counts`) and `libraries_cached` and `libraries_converted` (Metal library lookups that found or missed their entry, `victory_metal::disk::counts`). We checked the keys on our own logs (27 November, about 20 groups of runs that share a slot and a build folder). Each group's first run had 3,600 to 4,600 slow translations, and the later runs of the same build had 0 or 1. The exceptions (52 to 790) were shaders the first run never reached: the cold run was killed by the watchdog before prewarming finished, or the warm run went further. Most of those containers had never missed before. No key part changes between runs: the container's bytes, the `Options` text, the build key (the translator's sources, `Cargo.lock`, the compiler, this encoding, the loop limit), and, for libraries, the DXIL, the root layout text, the entry and the converter's path, size and mtime. A run is cold again after any change to `victory-shader` (except its `*_tests.rs` modules, which `build.rs` leaves out of the hash; `tests::test_modules_are_test_only` checks each is declared under a `cfg(test)`), `Cargo.lock` or `shader_cache.rs` (a new build folder, Metal libraries included), and in each `game-run.sh` slot, which has its own cache folder. Warm runs that still hit the title's watchdog (+0x23cf683, then +0x55e56f8) had no slow translations or conversions. Their world frames' first binds ended 23 to 27 s before the fault, and nothing was presented after that, so the stall there is not shader work. Test: `shader_cache::tests::a_second_run_reads_the_first_runs_translations`.
- **Compiler crashes** (`metal/crash-<key>`, `victory_metal::disk::remember_crash`): Metal's compiler service crashes on some pipelines (`XPC_ERROR_CONNECTION_INTERRUPTED`, or `Compiler encountered an internal error` on macOS 15; see [#181](https://github.com/LakshanSivakumar/Native-Victory-macOS/issues/181)), and Metal retries before it reports the crash: about 0.7 s a pipeline on macOS 27, about 30 s on macOS 15, on the frame. The same seven G-buffer pipelines crashed it in every run of the world (`vertex a1785729710c22b3 pixel 80b896aafd2ec5f4` and six others), so the crash is the pipeline's, not the load's. Render, mesh and compute pipelines each compile on a thread of their own (`archive::compile_render`, `compile_mesh`, `compile_compute`); one that takes over 60 s is refused for the run (10 s while the frame's thread waited for it; see "Pipelines off the frame"). A crash, reported in time or after the deadline, is remembered by the stage DXIL and the OS build (`kern.osversion`), so later runs refuse the pipeline at once ("Metal's compiler crashed on it on an earlier run"). An OS update, or deleting the files, tries them again. Shortcut: a pipeline that compiles correctly but takes over 60 s is refused for that run and isn't archived. A compile that ends in a crash also spends the rest of that frame's pipeline budget (`glue::compile_failed`, `prewarm::FrameBudget::spend`): in a run on 27 November (commit 38786fd) nine `XPC_ERROR_CONNECTION_INTERRUPTED` refusals, all in `frame~2259` between 05:19:27.027 and 05:19:34.304, spent 7.3 s of one frame waiting for compiles that died, about 0.85 s each. With the budget spent the frame's other new pipelines are put off as they are past its budget, and made in later frames, where the crash memory refuses the bad ones at once. A frame a crash spent is handed no new pipeline at all: `glue::compile_wait` gives it not even the 20 ms window a pipeline the archive holds takes (`FrameBudget::spent_by_crash`), because the compiler service is down for the rest of that frame. In the run after the fix (commit d52860e7) the first crash of `frame~2347` (`vertex a1785729710c22b3 pixel 80b896aafd2ec5f4`, after a 677 ms mesh compile) spent the budget, and the same frame's next pipelines were put off within 22 ms (`put_off` 1, 2, 4); 15 frames logged the warning and none paid a second crash. Earlier, with only the budget spent (d52860e7's first form), 12 pipelines of one frame were still tried in 0.22 s and each failed at once, refused and remembered as a crash of its own although the service being down was not the pipeline's fault. It is a host policy, as above: the crashing pipeline's own compile still costs the frame what Metal spent on it (677 ms in that run; up to the frame's remaining budget, about 10 s on macOS 15). One warning a frame says so: `a compile crashed Metal's compiler; no new pipelines this frame`. Tests: `prewarm::tests::a_spent_frame_starts_the_next_one_whole`, `native::glue::a_compiler_crash_spends_the_frame_budget`.

- **Prewarming** (`VICTORY_NO_SHADER_PREWARM=1` turns it off): each distinct shader the title registers is handed to the `shader-prewarm` threads (the performance cores but two, at least two, at the lowest priority of the default QoS class so the title's threads go first; `VICTORY_PREWARM_WORKERS=<n>` sets the number; a title thread that waits on a translation one of them holds lends it its priority) that call `Shader::native()` and drop the result, so translation happens during the title's load, off its threads. Without it the first world frame binds about 1,300 pipelines for the first time and translates each inline on the render thread; large compute shaders take 190-600 ms each (mostly structurisation), 60-70 of them add up to 25-29 s, and the title's own 30 s watchdog kills the game. `native()` is a `OnceLock`, so a bind that beats the pool waits for or does the translation itself, as before. The log says `shaders prewarmed n=<n> pending=<queued> dxil_mb=<held>` at each power of two; `dxil_mb` is the DXIL the prewarmed translations keep. Measured cold on an M5 Pro (series-s, 2026-11-27): the title registers about 21,600 shaders, the pool spends about 640 CPU-seconds on them (two thirds in the ~700 compute shaders of 64 KB or more; there are no larger pixel or vertex shaders), and the translations keep about 40 MB of DXIL while their containers are let go, so the prewarm adds no measurable peak memory (peak RSS 9.1 and 13.9 GB with it, 16.0 and 16.4 GB without; the spread between runs is larger than any effect). The world frame came 3-87 s later with it in those runs, within the spread of runs without it (158-202 s). On a cold cache, a pool of all cores but two took the cores the title's own threads needed: on an M5 Max (6 performance cores of 18; series-s, 27 November, a fresh cache folder per run) 16 workers dropped about 216 frames of the boot movie and menus in their first 50 s (39 seconds had a gap over 50 ms, the longest 1.9 s), and 4 workers about 50 (7 seconds, the longest 0.85 s), against about 70 for a warm cache with 16. With 4 the world still loaded (frame 2538 at 170 s, 1024 pipelines put off, no watchdog). Twelve of the 16 in the utility class was worse (freezes of up to 7 s): a title thread waiting on a translation a starved utility worker holds waits on its `OnceLock`, and the utility class keeps a thread on the slower cores. The pool takes first the shaders an earlier run bound (`victory_gpu::prewarm`). Each first bind adds the shader's short hash to `first-binds.txt` in the cache folder, beside the build folders. It names containers, not translations, so it outlives a translator change. The list is rewritten every 64 new entries through a temporary name, so a run the watchdog ends loses at most 63, and it holds at most 16,384. The next run reads it and queues those shaders ahead of the others, in the title's order within each queue. The log says `shader prewarm pool started threads=<n> first_binds=<listed>`. Tests: `prewarm::tests::shaders_bound_before_come_first`, `the_pool_is_the_performance_cores_but_two`, `the_list_keeps_earlier_runs_and_adds_this_ones`. For a run with no list (a tester's very first run), each frame has a budget of 10 s of wall time from its first new host pipeline (`glue::pipe`, `prewarm::FrameBudget`). Wall time, because the frame's thread also translates inline elsewhere (rectangle lists, extra parameters, thread counts): a first version that counted only the time spent making pipelines began putting them off 23 s into the frame. Once the budget is spent, a pipeline whose shaders are not translated yet is put off: its draw or dispatch is dropped that time, the result is not cached (a later draw makes it), and its shaders go to the front of the pool. The log says `pipelines put off for their translations so far put_off=<n>` at each power of two. This is a host policy, not console behaviour. It drops work only in a frame that would otherwise be held past the title's 30 s watchdog. A pass the title runs only once in such a frame stays undone. A compute pass that writes buffers is worse to drop than a draw: what it writes (counters, visibility lists, indirect arguments, data the title's CPU reads back) stays as it was, zeros on a first use, and the CPU may divide by it or follow it. While the pool is running, a compute shader that declares a buffer UAV (a four-dword descriptor) or a root UAV (`pipeline::writes_buffers_container`, read from its container before translation) gets a budget of its own, counted the same way from the frame's first new pipeline: `VICTORY_COMPUTE_OUTPUT_WAIT=<seconds>`, 20 s by default and at most 25, under the watchdog; 10 or less is the budget of the others. It is waited for once a frame like the others. One that is still put off is logged as a warning, with the shader and the wait (`a compute pass that writes buffers is put off`), so that a crash on data a pass never wrote can be traced to it. Shortcut: stores through addresses the title passes in constants (not declared as UAVs) are not seen, and thread-count variants (`glue::thread_pipe`) are put off as before. Test: `pipeline::tests::compute_programs_that_write_buffers_are_told_from_their_declarations`. Guessed graphics pipelines' rectangle-list and extra-parameter translations (`glue::guess`) and thread-count compute translations (`glue::thread_pipe`) are budgeted the same way. Once the budget is spent, one that is not made yet (`Shader::rect_ready`, `Shader::threads_ready`, or not on disk, `shader_cache::native_present`) runs on a `shader-put-off` thread, one per variant at a time, and the draw or dispatch is dropped until it is done. In a warm run on 27 November, one such extra-parameter translation took 114 s inline in the world frame. Test: `prewarm::tests::each_frame_has_its_own_budget`.
- **Warm-up ahead of a run** (`victory translate --cache`, no paths, on a Mac; `apps/victory/src/warm.rs`): translates the containers earlier runs kept, on every core (`--jobs`), with no title running. It is meant for the first run after the translator changed: that run's cache is cold, and its prewarm otherwise translates everything while the title loads (about 21,600 shaders, 100 s on 12 cores of an M5 Pro, measured 27 November). Each container a run translates is kept as the title passed it, once, under its short hash in `<cache>/native-shaders/containers` (`prewarm::keep`, from `Shader::native`): beside the list of first binds, so it outlives the build folders. A file whose bytes are not its name's is skipped. The warm-up does not read the game's files, as the Windows one does: the title hands the native host pieces (code, metadata, `graphics_containers` and `compute_container`) and the container is put together here, so the containers in the game's shader archive are other bytes with other cache keys. Measured on a full cache (27 November): of 25,985 distinct containers found in the files, 58 were the run's. Not covered: the translations a run asks for by how a shader is drawn (rectangle lists, extra parameters, thread counts), and the Metal libraries and pipelines, which need a pipeline's root layout and state; the run still makes those, and `--pipelines` stays Windows-only. No switch of its own: `VICTORY_NO_SHADER_CACHE` turns the keeping off with the cache. Measured on an M5 Pro, 24 GB (27 November): a run to the world keeps 21,596 containers, 322 MB. With four open pull requests merged that change the translator (a new build folder, empty), the warm-up went through all of them in 67.9 s on every core: 17,469 translated, 4,127 refused, none damaged. The cold run's prewarm took about 100 s for the same work, with the title loading beside it. The caches earlier runs filled hold as many entries with 6,141 and 5,429 refusals, on older translators. The run after it found them: `shaders_cached=21564 shaders_translated=2` at frame 1920 (`VICTORY_TRACE_SHADER_CACHE=1`), and its prewarm was done 19 s in, as on a warm cache. Tests: `warm::tests::the_warm_up_translates_what_a_run_kept`, `prewarm::tests::kept_containers_read_back_and_damaged_ones_do_not`.

A program with register-relative moves (`v_movrel*`, `v_swaprel`) is structured once fewer (`range::build`): its form with unbounded moves was structured first even when the bounded form was used. On synthetic programs of about 18,000 words with one such move, `range::build` went from 195-204 to 160-165 ms (nested branches) and 78-85 to 65-68 ms (shallow ones), release build, M5 Pro. Programs without such moves were structured once already. A program whose unbounded form does not structure is now tried bounded too.

Slow work shows in the log: a translation or a conversion of 20 ms or more logs `native shader translation` / `library conversion` with whether the disk had it.

Translations of 20 to 40 s (27 November; 44 to 48 KB pixel shaders) were lowering done over: `lower_graphics` lowered the whole program again for each join with an incoming value that has no DXIL form (574 times for one shader), and `fill_phis` now reports all the joins a pass finds, so two passes do. The shaders were refused in 30 ms until descriptor tracing followed dwords swapped by XORs, and then reached this. `descriptor_data` also searched every descriptor's sources for each load read as data: one table (`load_use`), worth about a tenth of the heaviest translations. The walk in `live_edges` is bounded separately (see "Liveness of phi edges"). A program with several such joins may now be refused for another of them than before, so tallies of refusals by reason shift without any shader changing between translated and refused. Test: `joins_without_a_value_are_found_in_one_pass` (`gfx_refusal_tests`) bounds the passes, not the time.

## Buffer atomic subtraction

DXIL's `AtomicBinOp` has no subtraction, so `buffer_atomic_sub` was refused by name (3 compute
programs in a 12,020-shader corpus, Series S boot to the menus, 27 November). It is now an add of
the negated data (`0 - d`): modulo 2^32 the dword left is the same, and the value returned with
`glc` is the old one either way. Over that corpus the 3 translate and no other output changes.
`heap_tests::a_buffer_atomic_sub_leaves_the_difference_and_returns_the_old_value` (`victory-gpu`)
runs it on Metal, wrapping below zero (1 - 3). The 64-bit, image and global forms are not
covered: no title shader in the corpus uses them.

## Integer pairs packed to 16 bits

`v_cvt_pk_u16_u32` and `v_cvt_pk_i16_i32` pack two 32-bit integers into one dword: src0 in the
low half, src1 in the high one, each saturated to 16 bits (unsigned to 0..0xffff, signed to
-32768..32767). Mesa's ACO selects NIR's `pack_uint_2x16` and `pack_sint_2x16`, which clamp, to
them. They were refused by name: 9 pixel programs in a 26,849-shader corpus (Series S boot to the
story load, 27 November). `split_wave_tests::integer_pairs_pack_to_16_bits_with_saturation`
(`victory-gpu`) runs both on Metal across both limits.

## Clamped integer sums and differences

The VOP3 clamp bit on `v_add_nc_u32`, `v_sub_nc_u32` and `v_subrev_nc_u32` saturates the result
as an unsigned number. LLVM's AMDGPU backend selects `uaddsat` and `usubsat` to these with clamp:
a sum that wraps gives 0xffffffff, and a difference below zero gives 0 (`Lower::integer`,
`SATURATING`). It was refused for every integer operation as "integer output modifiers": 8
compute programs in a 12,020-shader corpus (Series S boot to the menus, 27 November), each a
`v_sub_nc_u32 ... clamp` whose result goes to LDS. Over that corpus the 8 translate and no other
output changes. `split_wave_tests::clamped_unsigned_sums_and_differences_saturate` (`victory-gpu`)
runs both on Metal.

Saturating `clamp` is also followed on `v_add_nc_i32`/`v_sub_nc_i32` (`saddsat`/`ssubsat`),
carry-out `v_add_co_u32`/`v_sub_co_u32`/`v_subrev_co_u32` and `v_*_co_ci_u32` (saturating the
32-bit destination while keeping the un-clamped carry/borrow mask), `v_mul_{u32_u24,i32_i24}`,
`v_mad_{u32_u24,i32_i24,u32_u16,i32_i16}`, `v_mad_{u64_u32,i64_i32}`, `v_sad_*`/`v_msad_u8`,
`v_cvt_pk_{u16_u32,i16_i32}`, 16-bit/packed `v_add_nc_u16`/`v_sub_nc_u16`/`v_subrev_nc_u16`/`v_mul_lo_u16`/`v_pk_{add,sub,mad}_{u16,i16}`/`v_pk_mul_lo_u16`,
and float-to-half packing `v_cvt_f16_f32`/`v_cvt_pkrtz_f16_f32`/`v_cvt_pknorm_{u16,i16}_f32`
(`#515`; `addr_tests::clamped_integer_carry_mad_sad_and_half_packs_saturate_on_the_gpu`). Clamp on
bitwise/shift operations and `omod` stay refused.

## A half kept by one `v_fma_mix` and replaced by the other

The title's pixel programs often pack two f16 results into a register that still holds an input
they are done with, a barycentric (`v0`/`v1`) or the first half of an interpolation.
`v_fma_mixlo_f16 v1, ...` writes the low half and keeps the high half, then
`v_fma_mixhi_f16 v1, ...` replaces it (or the two come in the other order), and `exp ... compr`
writes the pair. The kept half has no DXIL form. A `v_fma_mixlo_f16` already recorded such a value
as unknown, with the low half it made in `low16`, but `v_fma_mixhi_f16` refused it outright.

Now either one records the half it writes (`low16` or `high16`) when the half it keeps is unknown,
and the other one (or a 16-bit `write_half` operation) keeps that known half and makes the value
whole. Operations that read only the known 16-bit half (`v_fma_mix*` `op_sel_hi`, `v_pack_b32_f16`,
`v_pk_*`, 16-bit VALU and SDWA word/byte selects, half-shifts, half-masks, `v_bfi_b32`, `v_bfe_*`,
`v_perm_b32`, `a16`/`d16` image and LDS half accesses, unguarded `v_mov_b32`/`v_cndmask_b32` copies,
phis whose transitive readers only touch that half, and compressed exports within the signature's
`SV_Target` columns) take `low16` or `high16` directly (#455; tests:
`export_tests::compressed_exports_and_half_ops_follow_known_16bit_halves`,
`export_tests::half_only_phis_and_overwritten_movreld_loops_translate_while_other_half_reads_refuse`,
and `shader_tests::known_16bit_halves_draw_across_mix_pack_joins_and_odd_compressed_exports`).
Guess: because GFX10 `exp ... compr` enables register pairs (`en` 0x3 or 0xf), a guessed 1- or
3-channel colour target gets a 2- or 4-channel signature; when `v_fma_mixlo_f16` wrote only the low
half of the final pair, the trailing high half is padded with 0 (while a missing half anywhere else,
or in a non-guessed 4-channel signature, stays refused).

Over a 12,020-shader corpus (Series S boot to the menus, 27 November), 91 shaders now translate
(90 pixel, 1 vertex), and no other output changes. They were refused as:
- "barycentrics read directly": 69;
- "the first half of an interpolation": 18;
- "a lane mask holding lanes elsewhere read as data: not written by a scalar ALU instruction": 3;
- "a descriptor built around a table in the code": 1 (vertex).

Each of the 91 has `mix` pairs. `mesh_tests::a_half_kept_by_mixlo_and_replaced_by_mixhi_draws_without_the_barycentric`
(`victory-gpu`) draws the shape on Metal in both orders: a pixel program that interpolates with
`v0`/`v1` and then packs (1.0, 0.5) into `v1` draws (1.0, 0.5, 1.0, 1.0).

## Barycentrics read as data

A pixel program's barycentric input VGPRs (`i` and `j` of each enabled pair) were usable only
through `v_interp_*`. The host interpolates by itself, so a program that read them as data was
refused, "barycentrics read directly". Most of these are the register a `v_fma_mixlo_f16` keeps
the high half of before a `compr` export (see above): the console exports those bits, so the
host needs their value.

They now come from `SV_Barycentrics`. RDNA2 interpolates P0 + i·(P1 − P0) + j·(P2 − P0), so `i`
and `j` are the weights of the second and third vertices: channels y and z.
- **Element.** One element per interpolation mode the program reads (DXIL 2 to 7: perspective or
  linear; centre, centroid or sample; D3D allows two). Pull-model barycentrics (`SPI_PS_INPUT_ADDR`
  bit 3, `<I / W, J / W, 1 / W>`) divide perspective-centre `SV_Barycentrics.yz` and `1.0` by
  `SV_Position.w` (`W`, declaring `SV_Position` in `ISG1` when absent); `POS_W_FLOAT` (bit 11)
  likewise supplies `1.0 / SV_Position.w` (`1 / W`), matching the hardware value console shaders
  invert with `v_rcp_f32` (#557).
- **Flags.** ShaderFlags bit 22 and `SFI0` 0x20000 are set.
- **When.** Only in a second lowering pass, for a program the first pass refused for a barycentric
  read (`lower_graphics`; joins the first pass gave up on for that reason are retried). The
  programs that only interpolate keep their translation byte for byte and declare no
  `SV_Barycentrics`.

Apple's converter maps the element to `[[barycentric_coord]]`.
`mesh_tests::barycentrics_read_as_data_weigh_the_second_and_third_corners` (`victory-gpu`) checks
the values on Metal: over a triangle from (−1, −1) with corners (3, −1) and (−1, 3), a pixel
program exporting `v0` and `v1` reads `(x + 1) / 4` and `(y + 1) / 4` at each pixel centre, so the
weights are the RDNA2 ones in that vertex order.

Over a 26,849-shader corpus (Series S boot to the story load, 27 November), 339 pixel programs now
translate, and every one of them also converts with Apple's converter. No other output changes.
They were refused as:
- "barycentrics read directly": 278;
- "a descriptor read only as data": 44;
- "a lane mask holding lanes elsewhere read as data: not written by a scalar ALU instruction": 17.

The last two also read a barycentric, which an earlier pass met first. 7 more go on to another
refusal.

## LDS instructions addressed by M0

`ds_append`, `ds_consume`, `ds_read_addtid_b32` and `ds_write_addtid_b32` have no address
operand and were refused as "an LDS address" (three compute programs in the story-load log of
issue #123). They are now lowered as the RDNA2 ISA gives them (12.13, 10.4):
- `ds_append` (`ds_consume`): one atomic add (subtract) of the count of the lanes running at the
  LDS byte address M0 + offset, done by the first of them, and its old value returned to all of
  them. The ISA calls the address "M0.base"; for LDS, M0 is the byte address itself, as LLVM sets
  it (`AMDGPUDAGToDAGISel::SelectDSAppendConsume` copies the pointer to M0 unchanged).
- `ds_read_addtid_b32` (`ds_write_addtid_b32`): the dword at offset + M0[15:0] + 4 × the lane's id
  in the console's wave.
They make the program use the console's lanes (`console_lanes`). Where the host splits a console
wave (wave64 on 32-lane host waves, a group of more than 32 lanes) an append or consume is still
refused, "ds_append or ds_consume in a console wave the host splits": the console makes one atomic
for the whole wave. As for other LDS accesses, addresses are taken as aligned and in bounds (the
ISA clamps append and consume by M0's size). The `ds_gws` group (GDS) stays refused, by name.
`addr_tests::lds_append_consume_and_addtid_follow_m0_on_the_gpu` (`victory-gpu`) runs them on
Metal, wave32 and wave64.

Guess: M0 that a compute program reads before writing it is LDS address 0. Three of the title's
compute programs append to a counter with `ds_append` at offset 0 or 4 and never set M0; one zeroes
LDS bytes 0 to 7 at address 0 and reads the counter back at 0 + 4, so the base must be 0. These
were refused as "a hardware SGPR input".

## Legacy multiply-adds on RDNA2 (#321)

VOP3 0x140 and VOP2 0x006 were named and lowered as GFX10.1's `v_mad_legacy_f32` and `v_mac_legacy_f32`: the legacy product (a zero factor gives +0 against anything), rounded, then the add. On GFX10.3, which is RDNA2, the same encodings are `v_fma_legacy_f32` and `v_fmac_legacy_f32`, one rounding: `llvm-mc -mcpu=gfx1030` assembles `v_fma_legacy_f32` to the bytes gfx1010 gives `v_mad_legacy_f32` and refuses the latter, and gfx1010 and gfx1013 do the opposite (`GFX10_3Insts` brings `FeatureFmaLegacy32Insts`). They are now lowered as DXIL's `fmad` of both factors made 0 where either is 0, which Metal fuses: `legacy_fma_tests` reads (1 + 2^-12)^2 - 1 as 0x3a000400, as `v_fma_f32` gives, where rounding the product first gave 0x3a000000.

## Scalar absolute difference

`s_absdiff_i32` was decoded but refused ("s_absdiff_i32 is not supported", one compute program in
the story-load log of issue #123). It is lowered as the RDNA2 ISA gives it (SOP2): the 32-bit
difference `S0 - S1`, wrapping, negated when negative as a signed number, and SCC set when the
result is not 0. `addr_tests::absdiff_is_the_magnitude_of_the_signed_difference_on_the_gpu`
(`victory-gpu`) runs it on Metal, wrapping cases included.

## 16-bit reads of inputs not marked 16-bit

A pixel shader that interpolates an attribute with `v_interp_p1ll_f16`/`v_interp_p2_f16`, or
reads its high half, when the stage data does not mark that input 16-bit (input flag bit 3) was
refused as "a 16-bit read of a 32-bit input" (three guessed pipelines in the story-load log of
issue #123). The refusal now says which, after a colon: "an f16 interpolation of an input not
marked 16-bit" or "the high half of an input not marked 16-bit". Nothing is lowered: what such a
read returns from a 32-bit attribute is not documented, and in a guessed pipeline the missing mark
may be the stage data's (guessed) rather than the program's.

### 16-bit parameters of guessed pipelines

The G-buffer passes' pixel programs interpolate attributes with `v_interp_p1ll_f16`/`v_interp_p2_f16`, low and `high` halves, while their mesh programs pack those parameters themselves (`v_fma_mixlo_f16`/`v_fma_mixhi_f16`, but also a packed dword moved by `v_cndmask_b32`). The two stages of a guessed pipeline are translated apart, and neither says which parameter dwords hold two halves, so they share a convention instead (`emit::graphics::HALF`; a guess of ours, not the console's layout): a guessed vertex or mesh program exports each parameter channel three times, as itself (`TEXCOORD<n>`) and as its low and high halves each widened to an f32 (`HALF<2n>` and `HALF<2n+1>`, rows after `SV_Position`), all interpolated. A guessed pixel program's f16 interpolation of attribute n reads the half it names from the matching `HALF` element and rounds it to f16; its 32-bit reads stay on `TEXCOORD<n>`. Interpolating each half as its own f32 is what interpolating that half computes, so this is right whatever the vertex side packed; it costs two more interpolated rows per parameter. Halves go only to parameters that may hold them (`packed_params`, a guess), judged by the sources of their channels' values, followed back through moves, `v_cndmask_b32` and joins: 32-bit operations (`*_f32` but 16-bit conversions, `*_u32`, `*_i32`) and literals with a low half of 0 are plain; packing and 16-bit instructions (`v_fma_mix*`, `v_cvt_pk*`, `v_cvt_f16_*`, `v_pack_b32_f16`, `v_pk_*`, `*_f16`) and literals that are no normal f32 (0x3c00, 0xffffbc00: halves) hold halves; loads, SGPRs, other literals and instructions are unknown; inline constants and program inputs count as no source (a mesh program's exports read, through joins, what lanes that export nothing on a path hold). A write to one word of a parameter's dword that keeps the other (`sdwa.dst_sel` with `dst_unused:UNUSED_PRESERVE`) is followed through the value it keeps: the console's vertex programs finish a packed half by zeroing the word a lane does not export (`v_cvt_f16_f32 v3, v9`, then `v_mov_b32 v3, 0 dst_sel:WORD_1`), and read by that last write alone the parameter looked plain, so its `HALF` rows were left out and the pixel program's `user(half10)` linked to nothing (one pipeline, the world's particle pass, 27 November). A parameter of plain sources gets no halves. The others get them in order: those of only 16-bit sources first, then those with some, then the unknown ones; the dwords (`TEXCOORD`) of the first kind come last, if there is room (a pixel program may read them as 32 bits, flat). The order matters because the title's G-buffer mesh programs export six to eight parameters, only one or two of which are packed (`v_fma_mixhi_f16` for .xyz and a `v_cndmask_b32` of 0x3c00 or 0xffffbc00 for .w), and the rest come from loads and float arithmetic. And only as many as fit: 31 elements for a vertex program (Metal's 124 scalar fragment inputs), and for a mesh program 32 KiB of outputs at 16 bytes an element per vertex (the converter's mesh size limit: 16 elements for the title's 128-vertex groups, measured by refusals of 3k + 1 elements at 2,048 bytes each). A pixel program reading a half the vertex side left out does not link. The first run with halves for every parameter had 36 mesh pipelines refused for their size; with halves only within the limit, 24 G-buffer pipelines still lacked the halves of parameter 5, 6 or 7 their pixel program reads (all six to eight parameters judged unknown, with halves for the first four). With the order above, a check of every guessed pipeline pair of a run (167, the containers dumped to a scratch folder with `VICTORY_DUMP_ALL_SHADERS=1 VICTORY_DUMP_REFUSED=<dir>` and their signatures inferred offline) found every pixel input among its vertex side's outputs, the 24 G-buffer pairs and 4 earlier `user(texcoord<n>)` refusals included. Both stages declare every `TEXCOORD` and `HALF` element four channels wide, whatever channels the code exports or reads: Metal links a fragment input only to an output of the same type, and the converter refused pairs whose pixel side read fewer channels than the vertex side exported (24 G-buffer pipelines, `user(half<n>)` "mismatching ... type(s)", in the second run; the pre-existing `user(texcoord<n>)` refusals are the same). Channels an export leaves out are written a copy of one it has, unread: the converter crashes (in its linker) on a mesh output whose channels are partly unwritten, or written a constant (found with hand-assembled pairs). shortcut: a parameter exported twice with different channels keeps only the last export's. A raw dword interpolated as bits would be wrong, and a flat one would lose the interpolation. Not covered: a 32-bit flat read of a packed dword keeps reading `TEXCOORD<n>` (exact bits only if the interpolation keeps them). Tests: `emit::graphics::tests::halves_go_to_parameters_that_may_hold_them`, `emit::graphics::tests::a_half_kept_below_a_zeroed_word_still_counts`, `victory-gpu` `mesh_tests::halves_of_many_parameters_stay_within_the_mesh_size`, `mesh_tests::halves_of_some_channels_link`, `mesh_tests::a_parameter_of_halves_only_reaches_the_pixel_program` and `mesh_tests::packed_half_parameters_reach_the_pixel_program` (a hand-assembled mesh program exports two packed dwords, the pixel program reads all four halves; the colours are checked on Metal).

`HALF` and `TEXCOORD` elements have different names but overlapping indices: `HALF<2n>` is param n's low half, not `TEXCOORD<2n>`. An extra `TEXCOORD` is added beside a `HALF` of its index (`emit::mod`, by name). Its values are copied from the original parameter (`Options::copy_params`), and that copy took `HALF` elements of the original index as sources too: it then wrote the original's `HALF` over the `HALF` of the new index, so the pixel shader read another parameter's half whenever that export came last. The copy now takes `TEXCOORD`s only (`Lower`'s copies; `heap_tests::an_extra_parameter_beside_a_half_of_its_index_links_with_its_own_values` checks the values on Metal).

A mesh program's halves are limited by room (16 elements for 128 vertices), so the guess drops the halves of the parameters it ranks last, and a pixel program that reads those was refused by the converter ("Fragment input(s) `user(half16),user(half17)` mismatching mesh shader output type(s) or not written by mesh shader": vertex 4d6904cfd6333fb1 with pixel 70f71c139ea48ac3, 7cc6a519d48ea775 with 2846720137c74a95, 421d204321c4c4c1 with ec7a82737e469daa). The guessed pipeline knows both stages: when its pixel shader reads a `HALF` the vertex or mesh shader lacks, that shader is translated again exporting the `HALF`s its pixel shader reads and no others, and only the `TEXCOORD`s it reads (or that `Options::copy_params` copies) (`Options::pixel_reads`, `glue::guess`). The new `HALF` rows start past every row the program had, since an export finds its parameter's element by row. Test: `mesh_tests::halves_left_out_for_room_are_exported_for_the_pixel_program_that_reads_them`.

## Bring-up diagnostics (native path)

Off by default, environment variables of the host process. The native host's switches that draws and submissions check are read once, at their first check (`env_set!`, and `VICTORY_TRACE_CONTENT`'s options), so setting one after the process started has no effect:

- `VICTORY_COUNT_GREEN=1`: each presented frame has nine pixels copied out after it is drawn (`victory_metal::present`); a frame whose pixels are mostly pure green (zero YCbCr planes, a movie frame sampled blank) is counted. Once a second stderr gets `present pacing t=<s> presents=<n> longest_ms=<gap> green=<n> partly_green=<n> green_total=<n>`: presents in that second, the longest gap between two, and green frames. Costs one small blit a frame.
- `VICTORY_TRACE_FAILS=1`: every title-to-host call of a bridged method table (the COM-style objects) whose result in `eax` is negative is logged with the object area, the slot offset, `this` and the title's calling address as an offset into the image (`from`). A method returning a pointer or a count shows up as noise. `=2` logs every such call.
- `VICTORY_PROFILE=<secs>`: times every title-to-host call (imports and the methods of bridged objects: count, total and longest, by `rdtsc` in the bridge) and logs the 40 with the longest total every that many seconds. Time inside a call includes waiting for the host's locks and any title code it calls back, so methods that are long everywhere (all of `0x118`, `0x428`, `0xc0` at about 150 ms) point at a lock someone else holds (here the native host's `TITLE` lock, held by `sync_textures`).
- `VICTORY_BUFFER_FAST=0`, `VICTORY_TABLE_CLEAN=0`, `VICTORY_MIRROR_BATCH=0`, `VICTORY_LIST_LOCAL=0`, `VICTORY_SYNC_PROBES_OFFLOCK=0`, `VICTORY_TIMER_IDLE=0`: independently disable the second host-lock pass's buffer path, clean-table checks, copy batching, local list locking, unlocked texture probes, and idle timer check. `VICTORY_MIRROR_CACHE_LIMIT=N` sets the snapshot bound (default 8,192). All are read at initialization/first use and add no logging. [Host-lock second pass](host-lock-second-pass.md) documents invariants, new frame-time counters, CPU benchmarks, invalidation tests, and remaining GPU validation.
- `VICTORY_FOLLOW_POOL_VIEWS=0`: heap buffer views one pool run holds are not followed when the title maps other pool pages under them (the state before upstream's #513; entries in bound tables are still mirrored again through their pool-generation stamp). For A/B runs of the cost of the follow pass. Read at initialization, no logging.
- `VICTORY_FENCE_BLOCK=1`: on macOS, a CPU wait for a fence (`SetEventOnCompletion` without an event) blocks on the fence's Metal event, at most 4 ms at a time, while no work is held that a pump could let go; with work held, and without the switch, it polls every 200 us under the title lock. Off by default, not measured in a world. From BareMetalVI 4fee2f37a (lakshan), without its GPU-side wait left behind at each slice.
- `VICTORY_NATIVE_HOST_THREAD=1`: on macOS, `ExecuteCommandLists` copies its lists' segments under `TITLE` and posts the rest of the submission (texture probes and sync, encoding, commit) to one host thread ("victory native submit"); queue signals and waits are posted in the same order. A present, a CPU fence signal, a page remap, and a resource, pipeline, descriptor heap, queue or fence made or released, and title memory given back, first wait until every posted job ran (a descriptor heap made does not). At most about 96 jobs wait: a thread that would post more waits for room. The host thread never frees the title's deferred memory. Off by default, not measured in a world. Ported from BareMetalVI 602650a23 (Demir Bülbüloğlu).
- `VICTORY_DENSE_ENTRIES=0`, `VICTORY_RECORD_LOADS=0`: disable the third host-lock pass (dense per-entry heap state, quick buffer mirrors and the Metal ownership slab; plain loads of descriptor records). Read at initialization, no logging. [Host-lock third pass](host-lock-third-pass.md) documents the invariants, the new frame-time counters (`miss_empty`, `miss_foreign`, `miss_dead_view`, `miss_unregistered`, `mirror_quick`, `record_loads`, `region_queries`, `hold_mirror`, `hold_fence`, `hold_resource`, `timer_pump`, `timer_fences`), the CPU benchmarks and the risks.
- `VICTORY_MIRROR_CACHE=0`: disable the native host's bounded descriptor-content cache for A/B runs. Restores decoding, resource/pool resolution and view lookup for each changed slot, including the original per-handle table-mirror path. The shared stamp storage and Metal residency optimization remain active. Default: cache enabled; this switch adds no logging. Compare identical world-frame windows with `VICTORY_TRACE_FRAME_TIME=1`.
- `VICTORY_TRACE_FRAME_TIME=1`: on macOS, one warning starting `frame time:` at the end of every `glue::present`, with `key=value` fields since the previous present (the first interval starts at the switch's first check). Times are milliseconds with one decimal; counts are integers. `wall` is the interval length; `lock_held`, `lock_wait` (summed over all waiting threads), `lock_takes`, and `lock_max_hold` describe `TITLE`, with holds split into `hold_submit`, `hold_sync` (texture sync jobs/apply), `hold_timer`, `hold_list`, and `hold_other`. `submits`, `order_wait`, and `sync_prepare` describe submission ordering and texture preparation outside `TITLE`; `pump`/`pumps`, `execute`/`executes`, `prep`/`cmds` (all input commands, including drops), `mirror`/`mirrors`, `remirror`/`remirrors` (table checks, including their mirror calls), `refresh_spans`, `twin`, and `backend` locate host CPU work. `mirror_same` counts already current mirrors; `mirror_cached` counts replayed content-cache snapshots (raw mirrors and lazy typed promotions); `stamp_revalidated` counts successful key-version checks after an unrelated resource change, shared by slots naming the same cached view. `mirror_buffer`, `mirror_typed`, `mirror_image`, `mirror_sampler`, and `mirror_null` count actual Metal heap entry writes by kind, including internal buffer tables and release clears; identical entries are excluded, a typed view that falls back to a raw buffer counts as a buffer, and zero-length buffers count as null. `view_made`/`view_cached` count creation/cache hits in `create_texture_view` and `texbuf_made`/`texbuf_cached` count texture-buffer views in `write_typed_buffer`; `entry_same` counts identical backend entries skipped. `set_commits`/`set_commit` count/time every heap residency-set commit, including creation, membership changes, the retirement limit and destruction (not the separate pool set); unchanged membership skips the commit. `set_adds`/`set_removes` count actual heap-set `addAllocation`/`removeAllocation` calls, including the heap buffer addition at creation but excluding destruction's `removeAllAllocations`. `safe_reads`/`safe_read` count/time table scans and device-mirror record reads, including per-record fallback reads. Table mirrors reuse the scanned bytes and completed stamp check; their `mirror` time covers entry preparation/replay. Direct device mirrors also include heap lookup and the record read. `device_mirrors`/`device_mirror` count/time `glue::mirror`, including its lock wait; `realize` times its `texture_placed`, `texture_created`, and `realize` calls inside the lock. `cbs` counts buffers committed by `submit_passes`, including split pieces; `passes_compute`, `passes_render`, `passes_blit`, and `passes_clear` count attempted passes by kind, with rectangular clears under clear and full attachment clears under render. `dispatches` and `draws` count Metal commands actually encoded, including indirect gate dispatches. `enc_compute`, `enc_render`, and `enc_blit` time pass encoding; rectangular clears, including their scratch render and copies, are charged to render. `commit` times command-buffer commit and `heap_sets` times `use_heap_cb`, including residency-set commits and attachment. `gpu`, `kernel`, `cbs_done`, `cb_latency`, and `cb_latency_max` cover buffers completed in the interval, with latency measured from commit to entry into the completion handler; `gpu_span` is latest GPU end minus earliest GPU start among valid completed-buffer timestamps, including gaps and overlaps, not a union or utilization. These buffer counters exclude the separate presentation buffer. `present` times the glue call, including its lock wait and any diagnostic delay; `drawable` times the worker's `nextDrawable`, which can finish in a later interval. `fence_wait`/`fence_waits` cover whole blocking fence-wait calls, including polls and sleeps; `fence_polls` counts explicit polls; `timer_ticks` counts timer refreshes. Timings are inclusive and overlap, so do not sum them to get `wall`; waits and holds crossing a present are charged when they finish, and relaxed atomic snapshot/reset boundaries are approximate across threads. The switch is read once; off, instrumentation does not read clocks, allocate, or update counters.
- `VICTORY_TRACE_GPU_FAILS=1`: on macOS, command buffers are made with encoder execution status, labelled (`q<queue> #<serial> t=<secs> waits signals passes`) and so are their encoders (compute: pipeline name and group counts per dispatch; render: draw count; blit: op count), and a command buffer the GPU fails is logged with `tracing::warn!` (timestamped, up to 200) with each encoder's label and state (Completed, Pending, Faulted, Affected). Without it the first 20 failures are an untimestamped `eprintln!`. It also logs each command buffer that took over 1 s to complete (`metal: slow command buffer`, with GPU and kernel times) and, at each submission, each one still in flight after 3 s (`metal: command buffer in flight`, once each; both capped at 100 lines). While work stays held (the `work held for a wait that does not hold` warning, when nothing is submitted any more) the same in-flight report is made, with a line giving how many command buffers are in flight, each queue whose order event is behind the command buffers encoded with it (`queue <title queue> at <reached> of <encoded>`), and the commands dropped so far at unmapped memory.
- `VICTORY_TRACE_WRITES=1`: on macOS, a warning for every bottom-of-pipe value write a list records (value, address, whether a pool holds it, the list), every memory-value wait (address, comparison, reference, the list) and every `ExecuteCommandLists` (queue and lists): which list of which queue owes the word another queue waits for. About 100 lines a world frame. Without it, a value write the host has to drop (its address in no mapped pool, or not preparable) is still a warning, once per page (`native host drops a value write`): a queue may wait for that word for good.
- `VICTORY_PLACED_AGAIN=1`: on macOS, a placed description placed again over other bytes than its host copy holds is read again at the next submission instead of when the scanner finds it (`Title::placed_again`). Off by default, an experiment: see "The opening cutscene's outfit".
- `VICTORY_VIEWS_AGE=<seconds>` (20 to 60, off by default; not tried in a game): the sweep below frees a view this long after it was last recorded or last seen named by a heap, and not before a whole scan and 8 frames have passed without it, instead of 60 s after it was last recorded. It frees nothing while a heap's memory cannot be read. The table still only shrinks past 524,288 live entries.
- `VICTORY_VIEWS_SWEEP=0`: keeps every view the title made for the run, as before the sweep. Otherwise, once the view table (`descriptor::VIEWS`) holds 524,288 live entries, a thread frees every 10 s the views with no resource object (constant buffers, placed views) that no descriptor heap names and that were not recorded in the last 60 s (`descriptor::sweep_views`): it reads the tag and index of every 32-byte slot of every view heap, shader-visible or not, and moves the generation of the others on, so a descriptor still naming one reads as stale (a null view, as for a released resource) and the entry is used again. In a 1080p world run (457fda68) the table grew by 380,000 views a minute, 99.7 % of them without a resource, about 145 MB of malloc a minute. Shortcut: a view named only from the title's own memory outside every heap, and not recorded for 60 s, is freed too. The log says `views no descriptor heap names freed` at each sweep (marked, freed, live, total, ms); the trace's host tables line counts them (`swept`) and the descriptors read since that named a swept view (`named after their sweep`); the first one is a warning (`a descriptor names a view the sweep freed`): the shortcut's case, to look at with `VICTORY_VIEWS_SWEEP=0`. Tests: `descriptor::tests::the_sweep_frees_unnamed_constant_and_placed_views_only`, `a_ring_of_constant_views_no_heap_names_is_freed`.
- `VICTORY_TRACE_STALE=<seconds>`: on macOS, every that many seconds (5 if not a number), whether what the heap entries show is what title memory holds (`stale check: ..`): the entries that show a texture; those written for a key forgotten or made again since (they still show the old host texture); the copies forgotten because another description took their address, how many an entry still shows and how many of those stand over memory that changed since; the live copies filled from memory that an entry shows, those the scanner does not watch, those whose memory samples differ from their upload now, and those that differed at the last check too with no upload in between (the copy did not follow its memory; up to 12 examples of each kind, with format, size and state); the placements of a description whose copy was live and those of them that found other bytes in memory than the copy's (`Title::placed_again`), and how long the scanner's last round took. Reads a few hundred bytes of every shown copy under the host's lock: 100-250 ms a check in the world.
- `VICTORY_TRACE_TEXTURE_SYNC=1`: on macOS, once a second, what keeping the host's textures in step with title memory cost (`texture sync in the last ..`): the submissions that read textures (batches), the textures and MiB they read (those never uploaded before, those read and found unchanged, the blank ones, those with memory that could not be read at once), the time under the host's lock (probing the hot textures, with how many of them went to be read whole; probing the blank ones; uploading), the time the submitting thread spent reading without the lock and the reading threads' time by step (read, hash, detile), and the placements that replaced another at their address (with how many of those had been at that address before). See "Texture sync without the host's lock".
- `VICTORY_TABLE_CLEAN_RANGES=1`: a descriptor table over entries other tables of the same submission were found clean in has only the rest read (after BareMetalVI); read whole from the first entry after one whose mirroring changed the resources. Not measured in the game.
- `VICTORY_TEXTURE_SCAN_MBPS=<n>`: on macOS, the texture scanner (the thread that hashes every watched texture's title memory to catch CPU writes no probe saw) reads at most `n` MiB a second; unset or 0 it runs as fast as it can. On a Mac near its memory limit the scanner keeps pulling the title's cold texture pages back out of the compressor (about 1 GiB a second each way on a 24 GB M4 Pro in the world); with a limit, a write to a texture that is neither hot nor blank is uploaded later (one round takes the watched bytes divided by the rate), so this is a speed switch that can show a stale texture for a while.
- `VICTORY_TEXTURE_SCAN_ROUND_MS=<n>`: the scanner spreads a round over `n` ms (or takes what reading takes, if longer), so that the delay is set rather than the rate. A write to a texture that is neither hot nor blank is found at the next round: at most one round (and 5 ms) later while the watched set stays the same, at most two when textures come and go, then shown at the next submission. Not measured in the game.
- `VICTORY_GPU_PAGES=1`: a render target or unordered-access texture is not uploaded for a change whose 64 KiB pages the GPU was all given to write through buffers (copies, fills, buffer views of dispatches) within 256 submissions. A CPU write into such a page is not seen, and stays unseen after the 256 submissions until those pages change again with no such buffer over them; one elsewhere is seen. A buffer view of a dispatch's table counts though the shader may not write through it, so a wide one hides more. `VICTORY_GPU_PAGES_SCAN=1` with it: a render target only such pages of changed is not read at a submission either. Not measured in the game.
- `VICTORY_PROBE_PER_FRAME=1`: the hot and blank probes share one time budget a frame; past it a submission probes 32 of each, so that a write to any of `n` blank textures is found within `n / 32` submissions (after BareMetalVI).
- `VICTORY_ARGS_IN_PLACE=1`: a translated draw's or dispatch's user data is written in the argument bytes themselves (after BareMetalVI); same bytes.
- `VICTORY_TRACE_RECORD_WRITERS=1`: for indirect mesh draws that leave no pixels. At each present with indirect mesh executions it logs `mesh records` (the frame's records, and how many had a group count of 0 in title memory as the execution was recorded; a culling pass that ran fills them on the GPU later, one that was dropped never does), `mesh record buffer holder` for each compute program, `ran` or `dropped`, whose descriptor tables hold a record buffer for unordered access (with the records in those buffers and the textures it reads), and `texture read by a mesh record buffer holder` with the compute programs that hold that texture for unordered access. Tables are read 64 entries deep whatever their length, so a holder is a candidate writer, not a proven one; the texture keys are those of the `VICTORY_TRACE_TARGETS` frame line.
- `VICTORY_TRACE_DISPATCH_FLAGS=1`: logs the first `DispatchX` with each flags value (`DispatchX: the first dispatch with these flags`, with its counts and the bits the host does not know: it knows 0x20 and 0x8000, see "`DispatchX` with thread counts"), and the first `ExecuteIndirect` of a type-105 dispatch, whose counts run as group counts.
- `VICTORY_TRACE_TITLE_LOCK=1`: on macOS, once a second, how long the native host's `TITLE` lock was held and waited for (`title lock in the last ..`), in all and for the 12 places in `native/glue.rs` that held it longest (by the line that took it; `timer refresh` is the 1 ms timer thread): count, held, waited, longest hold; and how long the submissions' first taking spent in `keep_named`, `keep_to_budget`, `give_up_covered` and the texture probes, and the `ExecuteIndirect` executions recorded (executions, records, time finding the pipeline, time recording the records). Every title call into the host (each descriptor write, each list method, each submission) takes this one lock, so its held time bounds a frame from below. Costs two clock reads and a small mutex per taking while on. In a world (two 200 s headless runs) the lock was held about 0.9 s of every second: the title's frame waits on it. The largest single holder was a submission's first taking (`keep_named` and `Title::sync_jobs`, ~13 ms each, 14-15 a second), and most of that was `give_up_covered` checking every one of ~9,000 covered placed copies (~120 ms a second); a sync now checks at most `COVERED_CHECKS` (512) of them, round-robin.
- `VICTORY_TRACE_COMMITS=1` (with `VICTORY_TRACE_GPU_FAILS=1`): on macOS, a line for each command buffer as it is committed (`cb commit #<serial> q<queue> t=<s>`, then its encoders: compute pipelines by shader hash with their group counts, render passes with their draw count and each pipeline's vertex and pixel hashes with its draws, blits with their fills) and one as it completes (`cb done #<serial>`, GPU time, failed or not). With `VICTORY_PASSES_PER_BUFFER=1` the command buffer the GPU never finishes, and so the pass, is the one committed and never done (#79).
- `VICTORY_TRACE_RESIDENCY=1`: times the residency-set calls (`add_commit`, `remove_commit`, `request`, `end`, `made`, `drop_commit`, `pool_commit`) and command buffer commits (`cb_commit`): each call over 50 ms is logged at once ("residency: slow call"), and once a second a line gives count, total and longest per kind, with the bytes and allocations of the last set seen. Lines the host's residency work up with wired memory samples (#79).
- `VICTORY_TRACE_HEAP_SET=<frames>`: every 64 frames, with the native-draws line, what the descriptor heaps' residency sets hold: textures and buffers apart, each allocation counted once over all heaps: all of them, those no table a draw or dispatch bound has named for that many frames (`idle_*`; each entry's last use is noted where tables are remirrored, `NativeHeap::used`), and those never named by one (`never_*`). Entries a shader reaches by indexing the heap itself are never seen, so `idle` and `never` are upper bounds. Measures what an eviction of idle allocations from the sets could save (#79).
- `VICTORY_PASSES_PER_BUFFER=<n>`: on macOS, the most passes of a submission in one command buffer (default 0: no limit, the whole submission in one; 1 is the safest value to try). See "Command buffers of at most N passes".
- `VICTORY_SUBMIT_TIMING=1`: one line per `ExecuteCommandLists` (`NativeHost::execute`), the submission's CPU time from entry to commit split into prep and encode+commit: `submit timing: lists=<n> cmds=<n> prep=<ms>ms encode_commit=<ms>ms total=<ms>ms`. Prep is everything before the passes are encoded (page following and per-command preparation: pipeline translation on first bind, descriptor remirror, memory syncs); encode_commit is `submit_passes` (encoding the passes into command buffers and committing them). For measuring how much of a world frame's CPU time submissions take (#461). Off, the cost is one read of the switch per submission.
- `VICTORY_TRACE_GPU_FAILS=1`: on macOS, command buffers are made with encoder execution status, labelled (`q<queue> #<serial> t=<secs> waits signals passes`) and so are their encoders (compute: pipeline name and group counts per dispatch; render: draw count; blit: op count), and a command buffer the GPU fails is logged with `tracing::warn!` (timestamped, up to 200) with each encoder's label and state (Completed, Pending, Faulted, Affected). Without it the first 20 failures are an untimestamped `eprintln!`. It also logs each command buffer that took over 1 s to complete (`metal: slow command buffer`, with GPU and kernel times) and, at each submission, each one still in flight after 3 s (`metal: command buffer in flight`, once each; both capped at 100 lines). While work stays held (the `work held for a wait that does not hold` warning, when nothing is submitted any more) the same in-flight report is made, with a line giving how many command buffers are in flight, each queue whose order event is behind the command buffers encoded with it (`queue <title queue> at <reached> of <encoded>`), and the commands dropped so far at unmapped memory. Each piece of a split submission (`VICTORY_PASSES_PER_BUFFER`) is traced as a whole command buffer is, under its own passes: `metal: slow piece` or `metal: failed piece` with its time, and it is in the in-flight report (a time-out carries no encoder states, so the labels are what names the pass). An indirect dispatch's label shows its record as title memory held it at encode time (`indirect[x, y, z]`), and every indirect draw goes through the gate so that the lines above can end with what the GPU read (`gpu read <compute shader, or "draw k" / "mesh draw k" by place in the pass> [counts]`, zeros for a gate that has not run yet); `metal: an indirect record past the most the gate runs ran nothing` names the first four records of each pipeline (or draw place) that asked for more than the gate runs (see "ExecuteIndirect on the native host"). Seen on 2026-11-27 and not explained: with this switch, 5 of 14 world runs of the day's builds (main with the indirect-dispatch limit) ended on the title's own watchdog at the first world frames (30 s without a frame, no GPU error, no command buffer in flight, the title's threads all waiting), against 0 of 9 without it; in the evening, on the maintainer's preview branch with the indirect-draw limit, 0 of 10 runs with it did. Compare traced runs with traced runs, and take a watchdog end of a traced run with care.
- `VICTORY_TRACE_WRITES=1`: on macOS, a warning for every bottom-of-pipe value write a list records (value, address, whether a pool holds it, the list), every memory-value wait (address, comparison, reference, the list) and every `ExecuteCommandLists` (queue and lists): which list of which queue owes the word another queue waits for. About 100 lines a world frame. Without it, a value write the host has to drop (its address in no mapped pool, or not preparable) is still a warning, once per page (`native host drops a value write`): a queue may wait for that word for good.
- `VICTORY_TRACE_FREED=1`: names host and GPU uses of title memory the title's allocator has freed. `XMemAllocDefault` notes every range it hands out, `XMemFreeDefault` the ones it takes back (the block header holds the size), and `Host::resolve` - the way every host and GPU use of title memory begins - logs any range it is asked to map that overlaps a freed span, with both ranges and a serial. Part-reuse leaves the freed ends beside it. What it cannot see: the title can hook the allocator, and pools it sub-allocates inside a live block free and reuse memory without any call here; this names the `XMem`-granularity class only (#339: a host copy or a GPU write into freed memory, one candidate for the corrupted pool links).
- `VICTORY_TRACE_TEXTURE_SYNC=1`: on macOS, once a second, what keeping the host's textures in step with title memory cost (`texture sync in the last ..`): the submissions that read textures (batches), the textures and MiB they read (those never uploaded before, those read and found unchanged, the blank ones, those with memory that could not be read at once), the time under the host's lock (probing the hot textures, with how many of them went to be read whole; probing the blank ones; uploading), the time the submitting thread spent reading without the lock and the reading threads' time by step (read, hash, detile), and the placements that replaced another at their address (with how many of those had been at that address before). See "Texture sync without the host's lock". It also logs the texture budget once a second (`host texture copies: ..`; "A byte budget on host texture copies" below), whose size `VICTORY_METAL_TEXTURE_BUDGET_MB=<n>` sets (off unless set). The figures are logged with the budget off too.
- `VICTORY_TRACE_RECORD_WRITERS=1`: for indirect mesh draws that leave no pixels. At each present with indirect mesh executions it logs `mesh records` (the frame's records, and how many had a group count of 0 in title memory as the execution was recorded; a culling pass that ran fills them on the GPU later, one that was dropped never does), `mesh record buffer holder` for each compute program, `ran` or `dropped`, whose descriptor tables hold a record buffer for unordered access (with the records in those buffers and the textures it reads), and `texture read by a mesh record buffer holder` with the compute programs that hold that texture for unordered access. Tables are read 64 entries deep whatever their length, so a holder is a candidate writer, not a proven one; the texture keys are those of the `VICTORY_TRACE_TARGETS` frame line. With compute shader hashes for a value (`VICTORY_TRACE_RECORD_WRITERS=<hash>[,<hash>...]`) the records watched are those of these shaders' indirect dispatches instead of the mesh records: the holders are then the candidate writers of their group counts.
- `VICTORY_SKIP_PIPELINES=<hash>[,<hash>...]`: drops every draw and dispatch of a pipeline with a shader of one of the listed 16-digit hashes (the hashes shader logs and traces name), on macOS as on the D3D12 path, to find which work puts a fault in the picture by taking it away. Each dropped one is counted in "native draws so far" ("a draw skipped by ...", "a dispatch skipped by ..."), and the pass trace notes it as skipped. Hashes of another length are warned about and left out. Off unless set; read once.
- `VICTORY_TRACE_PASSES=<dir>,<skip>,<presents>`: on macOS, an ordered trace of a few world frames, to find the first pass that writes nothing (`dive-lighting` research). It lets `<skip>` world presents go by (a present after 500 or more recorded draws; default 100), then for the next `<presents>` presents (default 4) writes to stderr, in the order each submission queues the work: `PASS exec=<submission> q=<queue> li=<list> ci=<command> kind=<draw|mesh|dispatch[..]|clear-rtv|copy-region|...> out=<"ran" or the drop reason> sh=[shaders] tg=[targets] rd=[shader-resource views] wr=[unordered-access views] none=<empty table entries> topo=<topology>` for every draw, dispatch, clear and copy recorded in the window; `PASSFAIL exec= li= ci= err=` for each of those the submission could not prepare (dropped then, e.g. "not in a mapped pool"); `PASSSUB exec= li= ci= changed=[entries]` when a noted draw's or dispatch's table entries read differently at submission than when it was recorded (the title rewrote them in between; D3D12 reads them at execution); `PASSUPLOAD` for each upload of title memory over a render-target or unordered-access texture; and, at the window's last present, `PASSTEX key= fmt= WxH at= nonzero=` (plus range, mean and non-finite counts for DXGI 2, 10, 24, 26) for every texture the window named, with a `.ppm` of each in `<dir>` (only formats the dump decodes; arrays skipped). A texture is written `<key>:f<DXGI format>:<W>x<H>@<title address>`, a shader-resource view of a buffer the host knows `<key>:buf`, of a null resource `null:f<format>:dim<view dimension>` (from its view description; it reads as zeros), and of anything else without a host texture `<key>:untracked`; a shader-resource view of a texture with a minimum LOD clamp is followed by `:clamp<n>` (in the resource's mips), and one with a component mapping other than the default (`0x1688`) by `:map<hex>`; a texture `PASSTEX` decodes no image of (block-compressed formats, placed textures too, which the listing now names), when it is a single 2D texture, gets `mips_nonzero=[..]` (the share of non-zero blocks in each mip of the host texture) and `title_mips_nonzero=[..]` (the same in title memory, mips before the tail); a view of placed memory that is a buffer `placed:buf`, and of any other dimension that is not a texture `placed-dim<dimension>`; tables are read to the entries the shader's binding names (24 for a dropped draw or a dispatch, and never past the heap). Set `VICTORY_TRACE_PASSES_DUMP_EACH=1` to dump at every present of the window. The listing also writes a constant-buffer view as `cbv:<address>+<size>:<dwords>` and a placed buffer view as `placed:buf:<address>+<size>:desc[<first ten description words>]:<dwords>` (the first 512 bytes, in hex), and `<slot>.past-heap=<n>@<index>/<heap size>` when a table names entries past its heap; `PASSTEX` reads a 3D texture whole and adds `depth=`, `slices_nonzero=` and `distinct_texels=`, and for a DXGI 2 texture of 16 texels or fewer, `values=[...]`. Constant buffers and buffer contents are game data too. Off unless set: the switch is read once, at the first present; outside the window every hook is one relaxed load of a flag and nothing is formatted or kept, and the commands are prepared once either way (a failure is reported from the submission's own preparation). Images hold game content: keep `<dir>` outside the repository. Runs that end with exit code 134 a minute or two after the window were seen with and without the trace on the same build (the dive's runs and the untraced c2comb run), so that abort is not the trace's.
- `VICTORY_TRACE_DISPATCH_FLAGS=1`: logs the first `DispatchX` with each flags value (`DispatchX: the first dispatch with these flags`, with its counts and the bits the host does not know: it knows 0x20 and 0x8000, see "`DispatchX` with thread counts"), and the first `ExecuteIndirect` of a type-105 dispatch, whose counts run as group counts; and the first three indirect dispatches of each pipeline (`an indirect dispatch`: its shader, the record's title address and the three words title memory holds there as the call is recorded, which is before the GPU writes them).
- `VICTORY_TRACE_IMPORTS=1`: the same for every import bound to a host function (name and DLL), whatever the result. Slow (millions of lines in a title's startup).
- `VICTORY_DSP_CONVOLVE=1`: on macOS x86_64, a mono 1,024-frame convolution stream of the audio DSP (in-world speakers, reverb) uses the impulse response the title supplies, instead of silence. A guess in part: the response's layout (2,048-point windows without the Nyquist bin) and the gain (2) are other ports' (BareMetalVI's pull request 716 by Demir Bülbüloğlu, after Yve's VIctory-NVIDIA eca45ac and foxhound 5126fa3). Off unless set; never listened to in a run.
- `VICTORY_MOUSE=1`: on macOS, windowed run, gives the title a GameInput mouse (experimental, off by default; from BareMetalVI's pull request 638 by Lautaro Cherro, whose author had not tried it in the game). A click in the window takes the cursor, F12 lets it go or takes it again, losing focus lets it go. Motion is a running total, fractions kept; a click shorter than a poll is read once. Any other value than `1` and `only` leaves it off. Only the 40 bytes every version of `GameInputMouseState` has are written, as the version the title uses is not established, so there is no wheel (the later, 56-byte version would find its own bytes there). `VICTORY_MOUSE=only` also drops the keyboard's stand-in pad, so the title sees only the keyboard and the mouse, except with a `VICTORY_KEYS` script, which drives that pad. Whether the title reads the mouse, or switches its prompts to keys, is not known.
- `VICTORY_KEYS=<seconds>:<key>[:<hold>],...`: on macOS, scripted input next to the live keyboard (below; the two are OR-ed): each key is held for `hold` seconds (0.2 without one, shorter than a world frame: `240:W:6` walks for 6 s) that long after `GameInputCreate`, and drives the stand-in pad (`Enter` is A, `Esc` is B, `Tab` is Menu; letters, digits, `Tab`, `Back` and the arrows as in the README). **Live keys (windowed run):** `window.rs` takes key-down and key-up events (macOS key codes, not characters; Cmd shortcuts are left to AppKit) and calls `gameinput::set_live_key` with the Windows virtual key; the macOS `Source::keys` returns them with the scripted ones, so the stand-in pad (`FALLBACK_BUTTONS`, shared with Windows) sees both. Held while down, released on key-up or when the window loses key status. Enter or Space is A, Esc or Backspace B, X, Y, arrows the D-pad, W/A/S/D the left stick (I/J/K/L the right, F/H the stick clicks), Tab Menu, V View, Q/E the shoulders, Z/C the triggers. **Controllers (windowed run):** while the window has key status, each loop turn `window.rs` reads one `GCController`: `GCController.current` (the one used last) when it has an `extendedGamepad`, otherwise the first connected one that has. The Xbox layout comes from the extended gamepad's elements, so a DualShock 4 (`GCDualShockGamepad`) and a DualSense (`GCDualSenseGamepad`) are read like an Xbox pad: Cross/Circle/Square/Triangle are A/B/X/Y, Options (`buttonMenu`) is Menu, Share (`buttonOptions`) is View. Those two profiles also have `touchpadButton` (found with `respondsToSelector:`), and its click is View too: our choice, as PlayStation titles use the touchpad for back and map. The PS button (`buttonHome`) is not mapped: GameInput has no Guide bit for titles, and macOS keeps it for its own overlay. `gameinput::set_live_pad` OR-s the result with the keyboard's stand-in pad. Each change of controller is logged once at info level (`controller: drives the pad`, with `vendor`, `category` such as `DualShock 4`, and `touchpad`). The window tests read a software gamepad (`+[GCController controllerWithExtendedGamepad]`, whose elements take `setValue:`), so the read path is checked without hardware. A headless run needs it to get past the title's engagement screen (below); `VICTORY_KEYS=$(seq 4 2 80 | sed 's/$/:Enter/' | paste -sd, -)` presses Enter every 2 s.
- `VICTORY_TRACE_LOADS=1`: at each access violation of the title, says for every register and the first 64 stack words that point into memory DirectStorage read what became of that read: `Waiting`, `Running`, `Failed`, `Cancelled` (its queue closed first), `Short` (past what it wrote), `Same` (landed, its first 32 bytes as read) or `Changed(read, now)`. The title rewrites pointers in what it loads, so `Changed` is not a fault by itself. Reads into physical pages are not followed. Off unless set; keeps 65,536 reads.
- `VICTORY_HOLD_BYTE=<hex address>:<hex byte>`: keeps one byte of title memory at that value, rewritten every 250 ms. Off unless set. For the build we test, `1471b6330:1` holds the pause flag of the title's init watchdog: when init takes over 30 s (game files on a network share or a slow disk), the watchdog otherwise ends the run before the start screen. The address is for that build only.
- `VICTORY_READ_CACHE=<dir>:<prefix>`: on macOS, keeps every 64 KiB block that DirectStorage reads from a file under `<prefix>` (checked after resolving links) in `<dir>`, as `<name>-<length>-<mtime>.data` (sparse) plus a `.map` with one byte per block, so a patched file gets a fresh entry, and a later run reads those blocks from local disk. For game files on a slow network share, where the first boot can spend minutes on reads. A missing block is fetched together with the missing blocks after it that the same read covers (up to 64). A run adds at most 12 GB; past that, reads go straight to the source. Each fetched run of blocks is synced before its map bytes are written, so a crash can lose blocks but never leave one marked present with no data. Nothing is evicted: delete `<dir>` to reclaim the space.
- `VICTORY_DUMP_THREADS=0`: the thread dump (and `VICTORY_DUMP_MEM`, `VICTORY_FIND_QWORD`) is taken once, instead of after a time: when the title first hits an `int3` (its asserts, at the first chance), or at its first access violation that no handler takes (its fatal-error path writes to address 0), just before the unhandled-exception filter. An access violation that a title handler takes does not use the dump up. A thread of its own writes the dump while the faulting thread waits for it, for at most 60 s (a long `VICTORY_FIND_QWORD` scan may be cut short by a fatal fault). The faulting thread shows in it as in host code; its registers are in the first-chance log line. Each thread is stopped only while its registers and up to 1 MiB of its stack are copied, and is unwound from the copy once it runs again, so a thread stopped inside a lock (the unwind tables', the allocator's) cannot hang the dump; this holds for the timed dump too.
- `VICTORY_FIND_QWORD=<hex>,<hex>,...` (with `VICTORY_DUMP_THREADS`): logs every aligned qword of resident readable memory equal to one of the values, with the 0x100 bytes from it; `@<hex>` stands for the qword at that address. Finds heap objects by their method table (data only).
- `VICTORY_PEEK=rva,rva,...`: at the first-chance exception log, prints those qwords of the faulting image (an operand above `0x10000000` is an absolute address), the qwords `rcx` points at, and a call chain by the unwind tables. An item `<register>+<hex>` (`rdi+108`) prints the qword at that register plus the offset, when the register holds a pointer: an object's fields at the fault. Use it with `llvm-objdump` on the title (analysis only).
- `VICTORY_TRACE_OWNERS=1`: who made the memory that comes to share pages (#15), logged as a warning (`VICTORY_TRACE_OWNERS`) with both owners when it happens: a new physical page view over another view (`xmem_physical::record`; the mapping paths unmap first, so it should not happen), page numbers past the 25 bits Grand Theft Auto VI keeps (`number >> 4` in 21 bits) with the page whose number it would rebuild, `VirtualFree(MEM_DECOMMIT)` of a range that still shows views (`MEM_RELEASE` gives them back first, `forget_physical`), and a title mapping (`XMemMapPhysicalPages`, its scatter form, the GPU's `map_alias`) outside every region `VirtualAlloc` or `XMemVirtualAlloc` made (macOS only). Each owner is the public call that made it (the outermost one on that thread), its range, pool id and page index, a sequence number and the title's return address from the host call (`image+offset`; on other threads 0 or a stale one). Off, nothing is recorded: the cost is one read of the switch per view, allocation and free.
- `VICTORY_DEBUG_PS=id`: every float export of every translated pixel program writes one colour, the low three bytes (red, green, blue) of the 32-bit FNV-1a hash of its console code (a container's `ACCC` code piece, as the `disasm` example takes it; alpha 1), so a target dump (`VICTORY_TRACE_PASSES`, `VICTORY_DUMP_TARGETS`) says which pixel program drew each pixel, and through the pass trace which draw and vertex program. Read a UNORM target (an sRGB one stores the encoded value). A translation switch (`VICTORY_DEBUG_PS` is in the cache key). Made for the world's G-buffer shards ("World geometry drawn as shards (open)"): the 40 pixel programs of the traced G-buffer draws have 40 different colours.
- `VICTORY_DEBUG_MISSING=1`: while translating, every read of a value the translator has no source for (a `Val::Missing`) prints a `READ <instruction> <reason>` line on stderr where it stops the program, so the log names the instruction that consumes the missing value, not only the one that defined it. Made for the refusal families of #407: a descriptor word is often carried through `v_writelane_b32`/`v_readlane_b32`, a join or a branch, and the refusal's reason alone does not say which reader wants it. Not part of the translation (in the test's `NOT_TRANSLATION`), so no cache key changes. Cost: one line per stopped program, nothing when unset.
- `VICTORY_TRACE_ROOT_SPAN[=<bytes>]`: root SRVs and UAVs whose title range stops being linear in its pool within `<bytes>` (default 1 MiB) of the root address (#15). A shader that does not read title memory reaches a root view through a view pair (`addr::root_view`): the pool from the mapping holding the address on, linearly, so past that mapping's end it reads and writes whatever the pool has next, not the title's next mapping. At each draw and dispatch a translated shader's root views are measured (`addr::linear_run`: following mappings that start where the last ended, in the same pool, at the next pool offset), and each one whose run is shorter is logged once per pipeline, root parameter and mapping (`a root view's range leaves its pool's linear run`, at most 2000): the pipeline's shader hashes, SRV or UAV, the dispatch's groups, the run, the first mapping, the mapping the title has where the run ends (`title_next`) and the title address of the pool bytes a pair view reaches there (`pool_next_is`). Root views of programs that read title memory (`through = "table"`) look each access up in the page table; they are logged too. Heap buffer views need no check: a range that is not linear in one pool wraps the title's own mapping instead (see "Heap buffer views not linear in one pool"). Off, the cost is one read of the switch per draw and dispatch. Run of 2026-11-26 (M5 Pro, Series S, crash at frame 2682): the 117 lines are all vertex shaders' root SRVs (root parameter 3, vertex fetch), and 30 of them do have a next title page elsewhere in pool 10 (pages mapped in descending pool order); no dispatch and no root UAV has a run under 1 MiB, so root views do not write the empty BVH nodes over other resources. Those vertex shaders read the wrong vertices past the first page, though: vertex and pixel programs now read root SRVs and UAVs through the page table (`root_memory` in `emit::lower`, with `zero_copy_memory`), one lookup per access, so they log as `through = "table"`; compute programs keep the views (no short run seen there). Tested by `a_vertex_root_view_follows_the_title_across_pages_apart_in_the_pool` (`addr_tests.rs`): a triangle whose first vertex ends one 64 KiB page and whose others start the next one, mapped elsewhere in the pool, was not drawn. Limit: the table has 64 KiB pages, so a page not wholly inside one mapping (mappings of 16 KiB) reads as zeros through it, where a view read it.
- `VICTORY_TRACE_DESCRIPTORS=1`: how many descriptor records the title rewrites with plain stores, which no device call reports (#43). `NativeHost::remirror_tables` compares each bound table's records with those it last mirrored at every draw and dispatch; with the switch on, the frame log (`native draws so far`, every 64 frames) is followed by a `descriptor remirror` line with the records changed and checked since the previous one, per frame, per heap (by its first descriptor address, most changed first), and the most changed in one submission (`NativeHost::execute`). It counts only what that check sees: the first 16 entries of each bound table (more when the shader's metadata says so), at the draws that bind them; it does not say which code wrote the records. Off, the cost is one read of the switch per table and per submission. `VICTORY_TRACE_DESCRIPTORS=sites` also finds which title instructions store the records, for the choice between patching those store sites and remirroring: at each `ExecuteCommandLists` the pages of every descriptor heap's records (the title's own view, not the GPU's) are made read-only (`victory_platform::watch`). The loader's signal handler hands every write fault to the watch first, whoever wrote: a fault in a watched page makes that page writable again and the store runs again. It counts as a site (the instruction as an image offset) only when the instruction lies in the title image and the address in a heap's records, so the device's own view calls and title stores that only share the page go on unseen. The handler takes no lock and allocates nothing: a fixed table of 4096 sites (overflow counted), and the watched ranges (64 at most) in two tables behind sequence counts, so that a store faulting while a submission replaces the ranges is still the watch's: the handler reads the table in use and the one before it, and pages are opened only once neither holds them. Opened pages become read-write, which descriptor records' pages always are (the device's view calls write them). The frame log then adds a `descriptor store sites` line: the distinct sites so far and the 64 with the most stores, most first. Limit: a page stays writable until the next submission, so what is counted is the first store into each page per submission, not every store; a site that only stores after another one opened the page is seen less often, or not at all. A kernel write into a watched page (a `read` into it) would fail with `EFAULT` instead of faulting. Off, the handler's cost is one relaxed load per fault.
- `VICTORY_WASAPI_WAV=<file>`: the audio device (`host_posix/wasapi.rs`) writes everything that reaches it as a float WAV - hearing exactly what the title's mixer produced, dry sound and (until #17 lands) silent reverb alike.
- `VICTORY_SHADER_LOOP_LIMIT=<n>`: a translated loop stops after this many iterations per entry, and a lane that reaches the limit leaves the program as killed (a pixel discards; a genuine loop of more iterations is cut short too). The default is 2^14 (a lane doing 2^20 passes took 60 to 195 ms on an Apple M5 GPU, where 2^14 take 1 to 3 ms). A lower limit shows whether such a loop is what makes a frame slow, a higher one whether the limit cut a genuine loop short. The value is part of the translation, so the shader cache keys on it.
- Diagnostics build only (`--features diagnostics`): `VICTORY_DUMP_REGISTRY=<dir>` writes the title's subsystem-registry state (the singleton, its tables and their raw memory) to files in that directory at the first title `int3`, so an assert that checks the registry can be read after the fact (#24), and `VICTORY_XMA_DUMP=<dir>` saves the context words (`<n>-<index>.ctx`) and input buffer 0 (`.xma`) of the first 32 XMA voices enabled, to test the decoder on a title's streams outside the title.
- `VICTORY_DSTORAGE_LOG` (any build, any value): every 3 s, a `dstorage state` line with the staging bytes held against the limit and, for each queue lane still holding work, its counts — unsubmitted, held, reads, statuses, running, and its capacity — so a lane that stops draining is visible in a log rather than only in the per-poll "a status entry is still pending" warnings.
- `VICTORY_FRAME_DUMP=<seconds>,<file.ppm>` (any build): once, that many seconds in, saves the frame last presented as a PPM and logs the frame count with the shader work refused so far.
- `VICTORY_DUMP_WRITERS=<substr>,...` (with `VICTORY_DUMP_TARGETS` set, since it works through the same capture): a buffer written by a pipeline whose shader hash contains one of the substrings has its first 64 MiB read when it is first bound, and the present logs how many of its dwords the pipeline changed and how many are not zero; such a pipeline's textures are dumped with the frame it first runs in (`victory-gpu/src/capture.rs`).
- Diagnostics build only (`--features diagnostics`), also: `VICTORY_PIPELINE_LOG=<file>` creates the file and writes one tab-separated line per pipeline key first seen — `created` (its shaders and the state it describes), `used` (its first draw or dispatch) and `built` (its host library's name, also from the pre-build) — so what a run creates can be compared with what the pre-build makes; `VICTORY_TRACE_SHADERS=<hash substring>,...` logs a noted command whose shader hash contains one of the substrings with everything it binds (all of them in a listed capture frame, the first 500 elsewhere); and `VICTORY_GPU_TIMING=1` reports, since the last frame-rate line, GPU time per kind of command and pipeline (ms and commands) and each list's wall time against the sum of its commands', and names the commands of a list during which the device was found removed.

The first-chance log (`seh::dispatch`) shows a breakpoint's `rip` as the `int3` itself, as Windows x64 does.

Instructions Rosetta does not run are skipped or emulated by the SIGILL path in `seh::signal`: `clwb`/`clflushopt` (skipped; a whole `clwb [p]; add p, 0x40; cmp p, limit; jbe/jb` flush loop is skipped in one signal, since the title flushes buffers of many megabytes a line at a time), `clzero` (zeroes the line, or the whole clearing loop), `monitorx`/`mwaitx` (skipped, the latter yields), and the SSE4a `insertq`/`extrq` (run on the saved XMM registers; the title uses `insertq` once its world loads).

## Sweeping a shader corpus

A translator change can be checked against every shader a title registers without running the title again: dump the containers once, translate them all with the tree before the change and with the tree after it, and compare what came out. Counts alone hide a wrong accept (a shader that still translates, to something else), so a sweep keeps a fingerprint of each translation's output beside its outcome.

**The corpus is game data.** The dumped containers are the title's shaders: the folder lives outside the repo and is never committed, attached to an issue or pull request, or sent to any service. Sweep files and `--show` output describe those shaders and stay outside the repo too. What goes in an issue or pull request is counts, shader hashes and refusal messages.

1. **Dump your own corpus** (needs the game; once per title build). Run with `VICTORY_DUMP_ALL_SHADERS=1 VICTORY_DUMP_REFUSED=<folder>`, the folder made beforehand: each shader the host translates is written there as `<stage>_<hash>.bin` (`Shader::native`, `victory-gpu`'s `pipeline.rs`). The prewarm threads translate every shader as the title creates it, so a run leaves all the shaders registered up to where it got, bound or not.
2. **Sweep each build**, in that build's tree (a `git worktree` for the base and one for the change):

   ```bash
   cargo run --release -p victory-shader --example sweep -- <folder> -j 4 > <outside the repo>/base.tsv
   ```

   The example (`crates/victory-shader/examples/sweep.rs`) is built with the translator of the tree it sits in and translates each container with the native host's options (`native::shaders::options`: `wave32_host`, `zero_copy_memory`). It prints one line a shader, sorted by name: `<file> \t ok|refused|panic|timeout|missing \t <fingerprint or reason> \t <ms>`, and the counts on stderr. `--list FILE` sweeps only the files named in `FILE`, one a line (the shaders of one refusal take seconds; `compare.sh --names` makes such a list). `--timeout SECONDS` (default 120) is how long one shader may take: past it its line says `timeout` and the sweep goes on without it. `--show` prints the host-side description (the `HostShader` but its DXIL) in place of the fingerprint.
3. **Compare.** `tools/corpus/compare.sh base.tsv` tallies one sweep: outcomes per stage, and the refusal reasons by count (code offsets and the numbers of a range taken out, so one reason is one line). `tools/corpus/compare.sh base.tsv new.tsv` says what changed, in four groups: **newly translated**; **REGRESSIONS** (translated before; refused, panicking or timing out now); **output changed** (translated before and after, with another fingerprint); **other reason now**. `--world FILE` takes the names of the shaders a reference run bound (`<stage>_<hash>.bin`, one a line) and adds how many of each count are among them: a change that helps those shows in the game at once. `--names TEXT` lists the files whose reason contains `TEXT`, `--show N` sets how many names a group lists, and `--self-test` runs the script on made-up sweeps (CI runs it).

Reading a comparison: no regression is the bar, and every "output changed" shader needs an explanation. It is either the point of the change or a side effect to understand before the change is kept.

The fingerprint is a hash (std's `DefaultHasher`) of the DXIL and of the `Debug` text of the rest of the `HostShader`. Two sweeps of one build are identical but for the times. Fingerprints compare only between builds of one toolchain with the same `HostShader` fields: a change that adds a field changes every fingerprint, and the comparison then reports every translated shader as "output changed". Give each tree its own target directory (cargo's default does that; one `CARGO_TARGET_DIR` for both does not): cargo decides what to rebuild from file times, and with one directory for two trees the second sweep can run the first tree's translator without saying so.

Not swept: the host's other translations of a container (`thread_counts` dispatches, rectangle lists, vertex shaders widened with `extra_params`), and everything after translation (the Metal Shader Converter and pipeline creation; `victory-metal --corpus` in docs/metal-backend.md covers those for a shader cache).

## Lane masks joined with data

A lane mask joined at a block entry with a register that holds data on one edge (the BVH walks
pop masks from memory) is, in a lane, that lane's bit of the number the edge brings: bit `i` of a
mask is lane `i` (RDNA2 ISA, EXEC and VCC). It is taken only where the wave takes one edge (a
uniform join) and with the console's lanes. Wave64 programs now take it too, the low dword for
lanes below 32 and the high dword above, from the high register's join on the same edge; they
were refused as "a lane-mask join of an untracked mask". What stays refused says why, after that
text and a colon: "data, on the host's lanes", "data, at a join of several edges", "data whose
high dword is not known", "a value the translation could not make", "an SCC or lane bit" or "no
value on that edge". `addr_tests::a_wave64_mask_joined_with_data_takes_each_lanes_bit_on_the_gpu`
(`victory-gpu`) runs such a loop on Metal with the host's options (a console wave as two host
waves): lanes 32 to 35 take their bit from the high dword. The story-load log of issue #110
(Series S) has three compute programs refused with the old message; whether they are this wave64
form is not known.
One kind of data is a lane bit on the host's lanes too: a constant of every lane or none
(`s_mov_b64 s, -1` or `0`, both dwords in wave64), whose bit is the same in every lane
(`Lower::all_or_none`). The G-buffer's pixel programs carry such a mask round a loop. It is
SCC's all-or-nothing (`s_cselect_b64 s, -1, 0`) on entry and -1 on the way round, which the
structure cannot join because it is no function of fixed lane bits. Of the 9,995 dumped pixel
programs, 338 more translate (7,172 to 7,510), and none regress. Test:
`emit::gfx_refusal_tests::a_pixel_program_joins_a_loop_mask_of_all_lanes_or_none_on_the_hosts_lanes`.
Data an edge brings is not needed at all where no lane of that edge reads its bit
(`Lower::unneeded_edges`). That now covers the else part of an if that reuses a data register as
a mask: the then part writes the mask, the lanes that skipped it bring the data to the join, and
the else part, a block further down, first clears its own lanes' bits (`s_andn2` by EXEC, where
every lane of the edge is in EXEC). A read in another block counts only where neither block is on
a cycle. Of the 9,995 dumped pixel programs, 273 more translate (7,606 to 7,879), none regress and
24 lane-mask joins stay refused (285 before); the vertex corpus is unchanged. Test:
`emit::gfx_refusal_tests::a_pixel_program_joins_data_an_else_part_clears_with_its_exec`.

A join of SGPR data whose every edge brings copies of one value is that value, whatever edges
the lanes took (`Lower::copy_leaf`, `copied_number`): the copies followed are `s_mov`, a swap's
last XOR (`structure::xored_back`) and a spill read back that the structure proved is the same
value on every path (`restored`). This follows from the instructions alone: a copy keeps every
bit, so the register holds the one number on each path. With console lanes (compute) a lane mask
leaf gives its ballot. The 32-lane programs that rotate a value through a mask's register by two
XOR swaps hit it: the second swap's last XOR gives back the first one's, which the structure
counts as a mask (it XORed the mask's register), so the copy had no number and the join was
refused as "a lane mask read as data". Joins of two different values stay refused. On the
tmi-agent corpus (21,600, `local/pr-stack` 4cd9e726 with the tile-class commits): 9 more
translate (compute `28a2afab9c479d55`, `825365a94651e7ea`, `9171e6576a99ef14`,
`b797dd042ea5b43c`, three pixel and two vertex programs), none regress, 3 outputs change (joins
now numbers: copies of an EXEC mask in `0ef1184e45342d20`, of a constant-buffer dword in two
vertex programs), and 137 compute programs move on to "a descriptor read only as data". Tests: `gfx_refusal_tests::a_join_of_swapped_copies_of_one_value_is_that_value`,
`a_join_of_copies_of_two_values_stays_refused`.

The resource tracer follows a descriptor spilled to VGPR lanes the same way (`Tracer::restored`,
`spilled`). When the VGPR is a phi, its edges agree when the values they spilled have one origin
in the copy propagation, not only when they are one value. The title's compiler restores a
spilled descriptor inside a loop and spills it again, so the loop's edge spills the restored copy:
another value with the same dwords. Comparing values refused all of these as "a descriptor
neither loaded nor built" (#400): 309 shaders of a 21,556-shader corpus (305 compute, 4 vertex).
With origins, 8 vertex programs translate (4 of these and 4 that were "a descriptor outside the
heaps"), none regress and no output changes. The 305 compute programs move on to "a view address
field the table gives as 0: a buffer's stride or swizzle" (290), "a descriptor's address or
format read as data" (14) and "a register joining a lane mask and data, read as data" (1). Test:
`resource::tests::a_descriptor_spilled_again_in_a_loop_is_still_the_load`.

Three more forms of a per-lane join, ported from VIctory-macOS 6f8fe556 (the ray-traced shadow
traces' BVH walks, `CS_RTShadowTrace32*`):
- An edge that brings a join of masks (a loop's back edge carrying what an inner region left in
  the register: that region's compare for the lanes that ran it, the header's mask for the
  others), or a mask spilled to VGPR lanes and read back, is that join (`Lower::restored_mask`).
- An edge whose lanes are in none of the masks the other edges bring, those masks being joins of
  masks a region made, reads 0 (`no_mask_lane_through_joins`): `no_mask_lane_on_edge` through
  joins, with the same reasoning (the compiler merges no value for those lanes, so where the
  whole wave skips the region the data there is a reused register).
- In compute, wave32, data written along the edge only (a region the other lanes skip reused
  the register for a constant-buffer or descriptor-table dword) is no mask for that edge's lanes:
  with the console's lanes, the lane's bit of the number, as at a uniform join, else 0. Only data
  made from no mask counts (`made_without_masks`: loads, inputs, and scalar work on them); data
  from before the region (it dominates the join, `dominates_join`) stays refused, and so does a
  mask XORed with data (`split_wave_tests::a_mask_swapped_into_a_pair_by_64_bit_xors_in_a_32_lane_wave_is_that_mask_at_a_join`).
Guesses: in the second form, where the whole wave skips the region, the data the skipping lanes
bring is never read as a mask; in the third, the mask was dead where the compiler reused its
register, so what the other edges' lanes read from it (their mask here; on the console, where the
region's write is the whole wave's, the data's bits) changes no result. Neither was checked on the
GPU against the console.
On the r81 corpus (19,127 containers, Series S, the native host's options), 22 more compute
programs translate (19,011 to 19,033): 19 by the first form (`0a5ecfee6b79e13b`,
`17af15c4015cb4b6`, `a53a7977fe762268`, ...) and 3 of the 7 traces, which need all three
(`534b3645dd344ab2`, `d50c03da6d935d87`, `ffd9788ba9fec033`); none regress and no output
changes. Two other traces now stop at a later join. Tests (`emit::lower::tests`):
`a_loops_mask_its_back_edge_brings_as_a_join_of_masks_lowers`,
`a_join_of_masks_a_region_made_is_no_mask_for_the_lanes_that_skipped_it`,
`a_mask_register_reused_for_data_a_region_loads_is_no_mask_for_its_lanes` (each fails without its
arm), and `a_mask_joined_with_a_reused_registers_data_lowers` (data from before the region stays
refused).

In a mesh shader, a uniform branch can skip a block that replaces a scalar mask with a
vector compare result. At the join each mesh thread uses its group index modulo the console
wave size to read its bit. Wave64 takes lanes 32–63 from the high dword on the same edge.
A branch or operand that depends on a first-lane read can differ between the host waves and
stays refused.

## Liveness of phi edges: a bound on the paths walked

`Lower::live_edges` decides which incoming edges of a join can bring a value to a read: it walks back from the read phis, carrying the last four branch conditions a lane took (`MAX_KNOWN`), and an edge is dead if they contradict. It kept every distinct set of conditions it had walked a phi with and compared each new one with all of them. Six of the title's pixel shaders (`0c138380aac06bee`, `1dc240e3ad667c4a`, `3b005093d9f023ac`, `6569ab9190d883bc`, `b84cdfce7b2dcc1e`, `cf5c1203d7f09fa0`) are branchy enough that a phi gathered thousands of sets (150 phis, 3,520 sets on one after 32,768 steps) and the translation never finished. Once the root-view and descriptor changes of late November let these shaders get that far, the world frame's pipeline of vertex `fd0cfdb9141c858c` and pixel `b84cdfce7b2dcc1e` stopped every run: the thread making it waited on the translation under the title lock, nothing else logged but the audio thread, and the title's watchdog fired 30 s later (+120-133 s, warm or cold). Now a phi walked with 64 sets (`MAX_PATHS`) is walked once more knowing nothing, which covers every later set; knowing less only keeps more edges live (a refusal at worst, never wrong code), as the existing rule of four conditions already does. Over the 12,279 containers one run translated (dumped to a scratch folder, translated offline by the `guess` example, arm64 release), the six now finish in 2 s each (two translate, four are refused for a lane mask read as data) and the other 12,273 give byte-identical results; the slowest translation is a compute shader of 10-11 s, before and after. Test: `emit::lower::tests::liveness_through_joins_of_many_conditions_ends` (six joins of twelve branches each: 0.02 s, 80 s without the bound).

## Lockstep: compute on a 32-lane host, refused or not shown right

The fast translation runs a program as one lane does (`structure`, decision 0003): a branch on EXEC is a branch on the lane's own bit. On a 32-lane host a console wave of 64 lanes is two host waves, and a cross-lane operation reaching across them (`lower/halves.rs`) needs both at a group barrier, which lanes that went separate ways never reach together; each such shape needed its own proof, and the rest were refused ("a cross-lane operation between host waves in divergent code", "LDS shared in a wave the host splits, in divergent code" and others).

In compute, `ds_bpermute_b32` reads within each 32-lane half. Address bits 6 through 2 select the source after the instruction offset is added (RDNA2 ISA §10.4.4). An EXEC-disabled source supplies zero. A split wave needs no group-shared exchange or barrier for this instruction.

A wave64 compute program refused that way whose group is one console wave (64 threads or fewer) is translated again in lockstep (`emit/lockstep.rs`): every host thread follows the console wave's one program counter. Each `s_cbranch_execz`/`execnz`/`vccz`/`vccnz` becomes `s_cmp_{eq,lg}_u64 mask, 0` and an SCC branch (`lockstep::branches`), and the structuriser (`structure::lockstep`) takes SCC of a mask operation as a test of the whole mask. A mask read as a number is the console's ballot (`wide_ballot`), the same in every thread, and so is every lane-to-scalar value: `v_readlane_b32` (`wide_read_lane`), and `v_readfirstlane_b32`, which in lockstep reads the lowest lane of the wide EXEC (`lockstep_first_lane`), not each host wave's own first lane. Every branch is then uniform across the group, every thread reaches every block and barrier the same number of times (loops too), and the exchanges are allowed everywhere. EXEC is only a predicate: what reaching a block no longer proves stays each vector instruction's guard (a register write keeps its old value where EXEC is off; a store is skipped). LDS takes a group barrier before and after each write (`lockstep::lds_barriers`), outside its guard: the other half's next read sees the write, and no half overwrites what the other has yet to read. Whole-wave code runs literally, not through the section simulation (`wave.rs`): every thread is there, DPP, `v_permlane16`/`x16` and `ds_swizzle` stay within the host's 32 lanes, and `v_readlane_b32` crosses the halves through the exchange. A program is refused by lockstep (its message is then the refusal) when a branch it cannot make uniform remains ("a branch not uniform across a console wave run in lockstep"). Groups of several wave64 console waves need more, since one wave's branches are not another's ("Groups of several wave64 waves" below). Before lowering, a static check (`lockstep::split_branch`) follows what each branch's SCC is made from: scalar inputs, lane masks (their number is the ballot), `v_readlane_b32` of a uniform lane, `v_readfirstlane_b32` and scalar work on those are the same in every thread; a VGPR input, a waterfall loop's first-lane read (each lane keeps its own descriptor dword) or any other scalar a vector instruction writes is not, and a branch on one is refused ("a branch in lockstep on a waterfall loop's first-lane read, each lane's own", "... on a scalar a vector instruction writes per lane", "... on a vector input") rather than left to hang at a barrier. Lockstep reuses the fast path's resource tracking: its program has the same values and sites, and a waterfall loop is proved on the program's own `s_cbranch_execnz`, which lockstep rewrites. None of the dumps measured below trips the check.

`VICTORY_NO_LOCKSTEP=1` turns lockstep off, to compare: a program gets what the per-lane form gives, or its refusal. (Nothing else is turned off: the mask joins and the LDS barrier below stay.) Tests (`victory-gpu`, Metal): `split_wave_tests::a_lane_read_behind_an_exec_branch_runs_in_lockstep`, `a_first_lane_read_in_lockstep_is_the_console_waves_first_lane`, `a_per_lane_loop_shares_lds_across_the_halves_in_lockstep`, `a_whole_wave_prefix_sum_behind_an_exec_branch_runs_in_lockstep`, `whole_wave_code_that_is_no_reduction_runs_literally_in_lockstep`; no GPU: `gfx_refusal_tests::a_lane_read_behind_an_exec_branch_translates_in_lockstep`, `lockstep::tests::a_branch_on_a_waterfall_read_would_split_the_halves_and_is_refused`.

Measured offline (27 November) on the 1,765 compute containers the HDR and prologue runs dumped as refused (Series S, `wave32_host` and `zero_copy_memory` as the game translates): main translates 189 of them today; with lockstep 285 (96 more, all wave64 groups of 64 threads or fewer; none of the 189 changed, since lockstep then ran only after a refusal). Of the 96, 35 were refused for a cross-lane operation or LDS after the split, 34 for lane-mask joins "on the host's lanes" or "at a join of several edges" (every join is uniform in lockstep) and 27 for whole-wave code the section simulation did not follow (run literally in lockstep). What lockstep still refuses in that class (188): lane masks as data it cannot express, "a lane-mask join of an untracked mask: a value the translation could not make" (53) and "a lane mask holding lanes elsewhere read as data: a scalar operation not modelled" (51), both from masks still being per-lane booleans in the structuriser; then "a hardware SGPR input" (15), others under 8 each. Not run this way: 74 refused programs whose group is several console waves (64 not for a descriptor), and 93 wave32 programs (one host wave each, no split; their refusals are lane-mask joins and descriptors), which lockstep did not take then (next paragraphs).

Wave32 compute runs in lockstep too, for the same reasons. Per lane, a mask written in an if or a loop some lanes skip is not known at the join for the lanes that skipped it, so reading its number there is refused ("a lane mask holding lanes elsewhere read as data: a divergent join"). A wave64 group of 64 threads or fewer already had lockstep to fall back on; a wave32 program had nothing, though it is the easier case: one host wave is one whole console wave, so a mask's number is that wave's own ballot, each branch need only be uniform across the wave, no exchange is needed, and a group of any number of waves qualifies (`lockstep::fits_wave32`). Title memory is allowed, as it is for wave64 in lockstep. LDS is too: a group of one wave takes lockstep's barriers around each LDS write (the console compiler leaves out `s_barrier` there), a larger one keeps the title's own, and each `s_barrier` must be on every path and in no loop, since a host group barrier waits for every wave. Left out, and refused as before: whole-wave sections and ray queries (untested in wave32), forward permutes, and title memory together with LDS (#439's exclusion, `console::clear_of_439`). In random programs of nested ifs, loops and mask operations (below), 64 threads each, the per-lane form refused 1,016 of 4,500 at a divergent join and lockstep none, with every value the model's. Not measured on the title's shaders, nor run on a GPU: how many of its refusals this takes is not known.

A wave64 mask whose dwords are written apart. A 32-bit instruction can write one dword of a 64-bit mask, on one path only or after the other (`s_mov_b32`, `s_add_u32`, `s_cselect_b32` on `s5` of the mask `s[4:5]`). Lockstep knew a mask by its low dword, so such a pair passed for the mask its low dword came from: the wrong lanes, silently, where only the high dword was new, or a refusal ("a lane-mask join of an untracked mask: data whose high dword is not known", "... a value the translation could not make"). In lockstep both registers hold the console wave's own numbers, so the pair is the lane's bit of the two (`Lanes::split`, `Atom::OpaquePair`), and `v_cndmask_b32` and a carry in find their mask by both dwords. A carry in may also be a number now (was "a carry-in from an untracked mask"). Lockstep always labels threads by console lane (`console_lanes`), not only where another instruction asks for it: a wave32 mask joined with data was refused there ("data, on the host's lanes"). None of this changed a program that translated lane by lane. Of 1,500 random programs that write masks as numbers, wave64 lockstep gave 15 wrong values and refused 234 (185 for the carry in), and wave32 refused 174; now all are the model's. Not measured on the title's shaders. Tests: `mask_random_tests::a_mask_whose_dwords_are_written_apart_is_the_numbers_in_them`, `a_wave32_join_of_a_mask_and_data_takes_the_lanes_bit`, and half of the random programs of `a_wave64s_masks_read_as_numbers_are_the_consoles` and its wave32 twin.

Groups that do not fill their last wave. The console's `s_not_b64 m, exec` in a group of 20 threads sets the bits of the 44 lanes the group lacks. Lockstep took EXEC on entry for "every lane", so its complement was "no lane" and its number 0 (wave64 groups of fewer than 64 threads; wave32 left such groups out for it). Where a group leaves lanes out, EXEC on entry is now a mask of its own whose bit every thread has (`structure::lockstep`'s `partial`), so the complement's number is computed from EXEC's, and wave32 groups of any size qualify. About one random program in twenty read such a number wrong, in groups of 20, 32 and 48 threads; now none does. Lane by lane translation had the same gap ("Programs that translated lane by lane" below). Test: `mask_random_tests::a_part_full_waves_masks_read_as_numbers_are_the_consoles`.

Groups of several wave64 waves. The console flow's schedules (if-conversion and "Synchronized multi-wave loops" below) already run such a group with a program counter for each wave, but only after one refusal, a divergent cross-half exchange, and with the console structuriser, which does not follow a mask read as a number at many joins. So a mask read where lanes that skipped its write join ("a lane mask holding lanes elsewhere read as data: a divergent join", "a lane mask read as data") stayed refused in groups of 65 threads or more. Lockstep's fallback now takes them (`lower::several_waves`): the same schedules, on lockstep's own branches and masks. It runs after every other path has refused, or first for a program whose per-lane values are not shown to be the console's ("Programs that translated lane by lane" below). The schedules' limits hold (`predicate::fits`: 1,024 threads, 256 without a loop, LDS or atomics; no waterfalls; every `s_barrier` proved; `VICTORY_NO_CONSOLE_FLOW=1` and the options that turn them off), and the group must fill its last wave (tried with 96 threads, some programs gave wrong values, so those stay refused). An early exit to a bare end needs no `keep_lanes_to_end` first: a wave that ended does nothing more in the schedule. Of about 25,500 random programs of 128 threads, 6,103 were refused so; now none is. Still refused: title memory written in a loop with an exchange ("a synchronized loop exchange inside an instruction guard"), and a few masks whose dwords are written apart. 11,533 programs of 128 to 1,024 threads, whose waves have different data and so branch apart, gave the model's values in the test executor. Not measured on the title's shaders, nor run on a GPU; the schedules cost many group barriers, so time a shader this admits. Tests: `mask_random_tests::several_wave64s_masks_read_as_numbers_are_the_consoles`, `a_wave64_mask_read_at_a_divergent_join_runs_in_lockstep`.

A join's number read late. A join of SGPRs that nothing reads as a number gets 0 on the edges where it is a lane mask. What reads it was collected before the joins were filled, but filling one can read another: a copy of the join on a later join's edge, or a mask join that takes a lane's bit of its number. Those joins kept their zeros, so a program translated and read wrong masks. `fill_phis` now fills again until no more joins are read (it did only for `Structured::literal`), and `fill_mask_phis` counts the joins whose number it takes (`read_number`). In 3,000 random programs in lockstep, 101 gave wrong values before, 1 with the first half of this alone, and none with both. Tests: `mask_random_tests` compares random programs, run by the test executor, with a model of the console's wave, for wave64 (64 threads) and wave32 (32 and 64 threads); a third of them read and write title memory through a page table, and a third pass values through LDS. 45,764 more programs than the test keeps agreed too.

Programs that translated lane by lane to other values than the console's. The per-lane form follows one lane; the console's wave has one program counter and one set of scalar registers. Nothing was refused where that shows, and the values were silently wrong. The random programs above, sent through the whole of `emit` and not only through lockstep, found six ways:

- a branch the console takes for the whole wave on a mask (`s_cbranch_vccz`, SCC of a mask) that `structure/votes.rs` left to each lane, because it could not show that the lanes disagree (masks of constants, of user data, of joins), or that its scalars differ;
- a mask read as a number, or tested, in a loop its lanes leave at different times or only some of them come to, or read past such a loop: a ballot has no bit for the lanes that are not there, and each lane keeps that of its own last trip;
- the same in a group that does not fill its last wave, for a complement (`s_not_b64 m, exec`) or a loaded mask: the console has bits for the lanes the group lacks;
- a mask that code some lanes skip changes for them too, and that is then read as a number: the skipping lanes bring their old bits to the ballot;
- a wave64 mask one of whose dwords is written alone, which the per-lane form knew by its low dword (above, for lockstep);
- a mask `s_wqm` makes, which the per-lane form takes as all lanes. In a pixel shader that only feeds derivatives. In a compute program lanes outside its quads then run what follows, unless a branch keeps them out.

`structure/proof.rs` now asks of a compute program, before it is translated lane by lane, whether it is shown to be free of all six. One that is not is translated in lockstep, if that takes it. What the check cannot settle (a walk that does not end, more mask logic than its limit) counts as not shown. If lockstep refuses, the program keeps the translation it had, so a program is not refused for it. (One made-up program, in about 700,000 runs, is refused that was not, for another reason: an SCC nothing wrote decides a branch through a register, which was taken as 0 without a word.) A wave64 program whose LDS leaves no room in the host's 32 KiB for what the halves exchange (a dword a lane) stays lane by lane. Where the check fires on a program that was right, that costs time on the GPU (lockstep runs every lane through every block some lane needs, and exchanges ballots between the halves), not values. One kind is known: a ballot of EXEC in a loop that keeps its live lanes in a mask.

`VICTORY_TRACE_WAVE_VOTES=1` prints a line for each branch made a vote and for each program the check would send to lockstep, with the place and the reason. The line does not name the shader, lockstep may still refuse the program, and one that goes there because its strict try (below) was refused has no line. `VICTORY_NO_WAVE_VOTES=1` keeps every branch per lane and turns the check off, for all its reasons.

Not looked for, and still wrong where a program does it:

- a scalar made in a region some lanes skip, or in the turns of a loop they left, and read by them after it (as data, or their bit of a mask). The console's register holds what the wave wrote; a lane that was not there reads what it had. The same for code only the lanes that are off fall into (a register written where no lane is on). A compiler puts the skip (`s_cbranch_execz`) there only as a shortcut, and must be right when the whole wave takes it, so a lane that is off there cannot need what the region writes (a guess about the console's compiler; the title's `CS_RTShadowTrace32HQ_TiledFarOnly` reuses registers so);
- a mask register the program reads before it writes it;
- a read of another lane that is off (`v_readlane_b32`, `v_permlane16_b32`, `v_permlanex16_b32` and DPP with `fi`, or a lane `v_writelane_b32` wrote), outside a whole-wave section: that lane may have gone another way. HLSL leaves the value undefined;
- a whole-wave sum in a wave64 group that does not fill its last wave, where the program is not translated lane by lane: the console flow and lockstep run the section as it is and read the lanes the group lacks. That is so with a first-lane or named lane read outside the section, which asks for the console flow (`console::preferred`), and where lane by lane refuses the section (a sum one lane adds to memory, a scan and a sum, a sum in an if and its else). The check sends no such program to lockstep, but a refusal still does;
- EXEC read as a number where it holds lanes the group lacks (`s_not_b64 exec, exec` or `s_mov_b64 exec, -1`, then `s_bcnt1_i32_b64`), in any form: the group's own lanes are counted;
- user data used as EXEC in wave64, which lockstep refuses;
- a dispatch counted in threads (`thread_limits`) that ends in a part of a group, in the console flow (a first-lane or named lane read outside a whole-wave section asks for it): the last group runs whole;
- a program lockstep never takes: a wave64 group of more than 64 threads that does not fill its last wave, a wave32 program with a whole-wave section, a ray query, both LDS and title memory, or a barrier not on every path, and any program on the other hosts (D3D12, D3DMetal): lockstep is the native host's (`wave32_host`);
- `s_wqm` in a compute program lockstep does not take, or of a mask whose number the lowering does not have there: every lane counts as on;
- a program lockstep refuses: in groups of several wave64 waves, a few masks whose dwords are written apart. The check finds them, and they keep the values they had;
- graphics shaders with one of the first five (in them `s_wqm` turns on the lanes derivatives need, as meant). The check covers compute only. Of the fixes below, two reach graphics too: the join at a loop's header and the carry in.

A group that is one console wave of 32 lanes is one host wave, taken to run in step, so its LDS gets no barriers. The test executor does not run it in step, and some such programs read another order there. That was so before.

And a hang, as before: a wave32 program with an `s_barrier` in code that outvoted lanes skip. Lockstep takes a wave32 barrier only on every path, so some threads never come to it.

Three joins of masks with data were wrong in the per-lane form itself. The first two are fixed there, the third stays a guess:

- in wave32, a number written in a loop and read as a mask on its next trip (`s_bfm_b32 m, 10, 3`, a loaded dword) was 0 for every lane where the join is per lane, a guess that the register was reused. Now a constant 0 or -1 is that bit, and any other number asks for the console's lanes, whose bit of it the lane takes; so does a mask read as a number through a join the structure takes for data. For a wave64 program, a host without 64-lane waves that does not split them (D3D12 through D3DMetal) is not asked, and keeps the guess;
- at a loop's header, "the other edge's mask is clear in this edge's lanes, so their bit is 0" (`no_mask_lane_on_edge`) counted the back edge's mask for the lanes that enter the loop. That holds where an if ends, not between a loop's entry and its next trip;
- the lanes that skip an if bring a register the if's masks replace (`no_mask_lane_through_joins`), and get no bit of it, as if the compiler reused the register. That is a guess where the structure knows what they bring and it is not 0 (`bool b = true; if (c) for (...) b = ...;`).

Where one of these, or the carry below, would have to guess, a first strict try (`emit::Strict`) refuses the program, which sends a compute program to lockstep. So does a try that asks for the console's lanes, which are tried next. If lockstep refuses the program too, it is translated as before, guess and all.

Six more faults of the lowering itself, found on the way:

- a carry in from a constant mask made the sum a missing value, which a later write in an if then kept as 0, and otherwise refused the program lane by lane. A compute program with one still goes to lockstep first. Where that does not take it, and in graphics, the carry is the constant's bit if the constant is 0 or -1. A program refused for it before can so be translated now, and have another fault of the list above;
- `v_permlanex16_b32` without `fi`, in code some lanes skip, read the register of a lane that is not there. The console gives 0 for a lane that is off (`bound_ctrl`), or leaves the destination as it was. `v_permlane16_b32` already did;
- SCC of a mask operation read past a branch that keeps it (`s_cbranch_vccz`), in lockstep and the console flow: the join of the ways brought 0 for it, or the program was refused. Now each way brings its own. SCC the program never wrote is taken as clear at such a join, and VCC it never wrote as clear: guesses that no compiler's program should need;
- the console flow made a ballot that a join asks for in the last block, not where its SCC is written. The bitcode writer's check stopped the translator there (`b = WaveActiveAnyTrue(m)` in a uniform if, `s_cmov_b64` on a waterfall's SCC);
- the number of a wave64 mask's high dword is the ballot of the one mask the structure pairs it with. Where the low dword is written again later, that is the later mask, and a join could read the number before the ballot is made: the bitcode writer's check stopped the translator there too. The program is now refused lane by lane (`Module::in_order`), which sends it to lockstep;
- the if-conversion for groups of several waves took a mask as 0 on an edge no lane takes by its own bit (`unneeded_edges`), though there each lane follows its wave.

Lockstep itself had three faults, which more programs would now meet. It lost one write: `v_writelane_b32` writes the lane it names whether that lane is on or not, and lockstep guarded it with the lane's EXEC, so a scalar spilled to a register lane inside an if could come back old. And it took `s_wqm` as all lanes, as the per-lane form does. Now each lane has its bit of the number `s_wqm` makes, so the check can send a program there for it. The last is in a dispatch counted in threads (`thread_limits`): the form that keeps the lanes past the count off (`structure_limited`) was built lane by lane, from the program as rewritten for lockstep, and in groups of several waves the count was dropped. Now it stays in lockstep with the count, and the check takes such a group as one that may not fill its last wave.

Measured with programs the test executor runs, against a model of the console's wave (`mask_random_tests`), not on the title's shaders or a GPU:

- 148,549 programs of plain mask code in groups of 48, 64 and 128 threads (160,000 made, less those that do not fit their group): 1,834 gave wrong values, 30 read group memory another lane had already written, and 10 stopped the translator; now none does. 4 are refused, as before.
- 42,251 programs of hostile machine code (branches over jumps, masks written a dword at a time, registers reused, loops left early): 362 gave wrong values, 27 stopped the translator and 121 were refused; now 1 is wrong and none is refused. That one reads, on an outer loop's next trip, a mask written in turns of an inner loop that some lanes had left, which looks like the first case above. None went from right to wrong.
- About 4,000 programs with atomics, whole-wave sums, lane reads and title memory, each in up to seven group sizes, 27,604 runs in all: 856 were wrong, 14 stopped the translator or the test executor and 1,058 were refused; now 441 are wrong, 1 stops the executor and 1,052 are refused. None got worse. 415 of the 441 have a whole-wave sum in a group that does not fill its last wave, as above. The other 26 read a register of a lane that is off or have a whole-wave section in wave32 that lanes come to apart.

The check's time depends on the program: 0.4 ms for random programs of 600 instructions, 15 to 110 ms for 4,000, and up to 260 ms for 7,000 (a test build; lowering the random ones takes 1 to 2 ms, 20 to 320 ms and 70 to 690 ms).

Taking out the check's conditions one at a time changes values in the tests, but for eight. Six are kept as caution: a scalar remade on a loop's later trip (`skewed` in `Lanes::idle`), numbers that are no mask (`Lanes::number`), a mask read past the loop that made it, one low dword with two high ones read as a number, what is made outside every loop from a mask not known to hold only its own lanes, and the logic limit. In 1.1 million random programs, run on an earlier version of the check, none of the six decided a value. The seventh, `Atom::Any` in `made_of`, cannot come up here: only `structure_literal` makes that atom. The eighth, in `votes.rs`, takes a pair of joins read as a number for two registers, not one mask; without it more programs count as not shown.

Tests, in `mask_random_tests`: `the_form_a_program_is_given_has_the_consoles_values`, `a_program_whose_lanes_would_differ_from_the_wave_has_the_consoles_values`, `a_branch_the_wave_takes_whole_takes_the_outvoted_lanes`, `what_lanes_leave_behind_is_the_waves`, `what_a_join_brings_of_a_mask_is_the_waves`, `a_mask_with_one_dword_written_gives_each_lane_its_bit`, `a_lane_written_by_name_in_lockstep_may_be_off`, `a_lane_read_from_the_other_row_may_be_off`, `a_mask_written_in_an_if_of_a_loop_is_the_waves`, `a_quad_mask_in_lockstep_holds_its_quads`, `what_no_instruction_wrote_is_clear_at_a_join`, `a_dispatch_of_part_of_a_group_stays_in_lockstep`, `a_bit_that_is_a_guess_goes_to_lockstep_and_refuses_no_program`, `a_pixel_programs_join_of_a_mask_and_data_is_not_refused`, `a_program_refused_every_other_way_keeps_its_guesses`, `a_program_that_fills_group_shared_memory_stays_lane_by_lane`, `a_part_full_groups_whole_wave_sum_is_the_consoles`, `a_host_without_wide_waves_is_not_asked_for_them`, `ifs_loops_and_votes_stay_lane_by_lane`; and `wave_vote_tests` in `victory-gpu` (which needs the Metal Shader Converter): of its 74 forms known to be wrong, 63 are right in the test executor and no longer listed.

A write of LDS after another lane's read, in a group that is one console wave of 64 lanes. The console compiler leaves out the group barrier there, since the wave runs in step. The host's two halves do not: one could write a word before the other had read the old one. The shared pass (`lower/barriers.rs`) put a barrier before such a write; the native host's own copy of it knew only a read after a write. It now is the shared pass, on the native host's choice of blocks. A write or read that only some lanes reach still gets none, as before. Test: `lower::native_tests::a_native_write_after_another_lanes_read_syncs`.

### Lane-mask phis and post-loop ballots read as data (#524)

`Lower::mask_number` previously searched only `p.blocks[b].insts` for a mask outside `st.active` and refused any phi value there as `"a lane mask holding lanes elsewhere read as data: a program input"` (93 shaders in the 28 November corpus, 32 in the world run `#521`), while wave32 `s_movk_i32`/`s_cmovk_i32` masks fell out of the `_b32` suffix strip as `"written by a scalar instruction of the other width"`. Four sound shapes now lower:

* **`EXEC` shadows at joins (`Lanes::exec_copies_at_joins`).** Strips copies (`s_mov`, three-XOR swaps, constant-lane VGPR spills) on both `EXEC` and the candidate SGPR pair and solves coinductively across joins, so loop-header shadows restored via `s_mov exec, s` or nested loops enter `st.active`.
* **Unchanged mask webs (`Lower::unchanged_mask_pair`).** A phi pair whose taken edges copy a single mask pair strictly dominating the join evaluates to that pair's dwords directly, even inside a divergent loop.
* **Wave-converged ballots (`Lower::phi_mask_number`, `Lower::post_loop_inst_ballot`).** At a wave-converged join (or at a post-loop wave-converged block dominating all data uses of an inactive-preserving loop mask), every lane's `Atom::Phi` / mask boolean holds its console bit, and `wide_ballot` reconstructs the scalar mask across the wave (and across split 32-lane halves). Joins where a skipped arm or loop back-edge can alter inactive lanes' bits (`s_not`, sibling arms bypassing an earlier write) are refused as `"a lane mask holding lanes elsewhere read as data: a divergent join"`.
* **Loop-local accumulators and wave32 `s_movk_i32`/`s_cmovk_i32` (`Lower::loop_local_mask_phi`).** Single-preheader, single-latch loop masks whose scalar values never escape the natural loop (except pure `EXEC` restores) lower via `fill_phis`; wave32 `s_movk_i32`/`s_cmovk_i32` masks lower directly (`0`/`-1` only in `MaskData::Host`). Tests: `mask_tests::lane_mask_phis_and_post_loop_ballots_lower_and_reject_unsound_divergent_joins`, `split_wave_tests::lane_mask_phis_post_loop_ballots_and_wave32_movk_masks_run_on_the_gpu`.

### If-conversion for groups of several console waves (#376)

`emit/lower/predicate.rs` implements the acyclic part of this design for wave64 compute
on a 32-lane host: 65–256 threads, no LDS communication or atomics,
waterfalls, indirect branches, conditional execution-mode changes or loops. It is tried
only after the fast path reports a divergent cross-half exchange. The existing
`keep_lanes_to_end` retry has priority; programs it already handles keep their output.
A failed proof preserves the original refusal. `VICTORY_NO_CONSOLE_FLOW=1` disables this
fallback too; the existing, off-by-default `VICTORY_TRACE_CONSOLE_FLOW` diagnostic reports
`console if-conversion: translated` or the candidate's refusal.

All threads visit the original blocks in topological order. Each original edge carries
a console-wave predicate, computed with `console_branch` and full 64-bit ballots. A block's
predicate is the OR of its incoming edges. Data, SCC, mask, descriptor and spill joins select
on those edges instead of using CFG phis for the removed branches. Vector writes retain
EXEC as well as the wave predicate; instructions that ignore EXEC still do so. Resource
accesses stay inside the wave predicate, including scalar loads, so an untaken arm does not
speculatively access a descriptor or address. Guarded results join before later uses.
Whole-wave code runs literally, and first-lane reads use the full EXEC through the existing
console-flow helpers.

Exchanges stay outside resource and EXEC guards. Each console wave uses its own pair of
slots in the existing `xchg` array; different console waves do **not** exchange their values.
A cross-half exchange still takes two group barriers, independent of the number of console
waves. The final emitted CFG is checked to be acyclic, with every exchange barrier on every
entry-to-return path and every value dominating its uses (including values produced by
instruction-level guards). A candidate that fails either check stays refused.

The cyclic extension below uses a group-wide active condition: a console-uniform loop
condition is not necessarily group-uniform. LDS also requires the phase/order proof
described below. Neither a half-local first-lane approximation nor a barrier under a
divergent condition is allowed.
The 256-thread limit is a conservative cost bound, not a measured hardware limit: all waves
execute both arms' arithmetic. Measure execution cost before raising it.

The 27 November 19,104-container audit has 54 total refusals, 38 for divergent cross-half
exchange; this bounded path translates seven shadow variants, leaving 47 total refusals and
31 in that class. GPU execution and shadow rendering are pending coordinator validation.
See [the site inventory, exact changed filenames, tests and reproduction commands](shadow-if-conversion.md).

### Synchronized multi-wave loops

`emit/lower/synchronized.rs` extends that fallback for cyclic programs and for
acyclic LDS/atomic programs, with 65–1024 threads. Pure acyclic if-conversion
retains its 256-thread bound. It uses the existing full-console scalar/EXEC lowering and
resource predicates. `emit/bitcode/synchronized.rs` carries a console PC, previous
block and numeric SSA state per wave. All threads repeatedly visit every console
block and its instruction guards in a fixed order. A matching PC commits the
original block's values and edge; inactive waves retain state and skip resource
effects while still participating in every exchange. Phis select their original
predecessor's saved values before any updates, including nested-loop backedges.

Every instruction guard must reconverge before wave operations/barriers and the
region tail. The final emitted CFG must have no cycle except the generated group
back edge, all barriers must be mandatory on that traversal, and SSA dominance
is checked to a fixed point. Nonuniform branch sources keep their exact lockstep
refusal. The PC/SSA rewrite is bounded to 65,536 added instructions and 16,384
numeric carried values, plus the group votes and LDS fences described below;
there are no per-iteration body copies.
The original per-console-loop limit counters remain in place.

At the traversal's end all launched threads publish their active flags in disjoint
existing exchange slots, take a TGSM group barrier, read/OR the same host-wave
representatives and take a second barrier before slot reuse. Only this group-wide
OR chooses the back edge. Finished waves therefore remain at all exchanges while
another wave continues. This avoids relying on an unvalidated per-pair atomic
counter/poll barrier and its visibility, reuse and residency/progress assumptions.

Round 3 adds mandatory title phases and guarded LDS accesses. Before scheduling,
every title barrier must be outside cycles and on every original exit path
(`once_blocks`); the existing empty-EXEC exit retry retains priority. Each title
barrier splits its console block into regions. All waves park at that barrier PC
until a group vote proves every wave has arrived, then cross the phase together.
Repeated polling fences do not replay source effects. LDS accesses have collective
fences before/after, with loads, stores and atomics under wave reach plus EXEC.
Inactive lanes preserve old results and never dereference their LDS addresses.
The phase fences include UAV memory for scheduled buffer/image/global effects.

D's four 1024-thread classify helpers pass after the existing empty-wave retry;
E and F pass the static phase proof directly. Two G worklist programs pass;
six G programs and I retain exclusions for waterfalls or cyclic title barriers.
J's acyclic 1024-thread buffer atomics also translate. Source elections use full
64-bit EXEC, so elected LDS atomics execute once per console wave, and first-lane
returns reach both halves even when one half has no active EXEC lanes. Per-lane
buffer/global add, unsigned-min and compare-exchange use the existing thread
atomics. Unlisted atomics/DS operations, GDS, waterfalls, unresolved indirect
control, scalar memory effects and conditional mode changes stay excluded.

A safety-limit escape in a schedule with title barriers cancels the whole group
at the latch; conditional loops cannot use their ordinary exit to release an
incomplete phase. Earlier schedules without title barriers retain their limit
behavior. The full-console exchanges, LDS fences and title polling all execute on
every traversal. F has 67 exchanges, 38 LDS sites and five title barriers: **229
group barriers per traversal**, including continuation/cancellation. At 1024
threads a group vote reads 32 representatives per thread (32,768 loads), and
exchange scratch uses 4096 bytes in addition to title LDS. Hardware cost remains
unmeasured; this implementation favors a checked ordering over dispatch speed.

`VICTORY_NO_CONSOLE_FLOW=1` disables this extension too. The existing off-by-default
`VICTORY_TRACE_CONSOLE_FLOW` reports region/live-instruction counts, title-barrier
and prologue/scheduled LDS-site counts, prologue/per-traversal barrier counts, and
`console schedule: translated` or the precise failed proof. The round 3 sweep of
19,104 containers has **19,081 translated, 23 refused**: twelve new successes,
zero changed fingerprints among the prior 19,069 successes. Seven of the old
divergent-exchange set remain: two retain that literal message, five now report
`a title barrier not proved exactly once on every group path`.

The [round 2 report](shadow-synchronized-loops.md) records the earlier loop proof.
The [round 3 report](shadow-lds-atomics.md) gives the phase/atomic proof, per-class
ordering findings, precise remaining refusals, cost accounting, synthetic value
tests and exact coordinator GPU commands. GPU values, pipeline acceptance,
resource limits, dispatch cost and rendered shadows remain unverified.

## Console pipeline descriptions (device slots 0x1c8 and 0x218)

Observed at run time (`VICTORY_DUMP_DESC=1` dumps the first descriptions and the bytes behind every pointer and size pair). Grand Theft Auto VI creates most of its pipelines through these two device methods, `(this, desc, iid, out)` with the pipeline state's IID.

* **0x218, compute.** `desc` is a root signature object pointer and one 0x60-byte record: pairs (pointer, size) of the pipeline registers (0x1c bytes), the hash (0x14), the GFX10 code and the metadata, then two pointers and a 64-bit hash. These are the entries of kinds 0, 1, 6 and 7 of the `FSPX` layout `victory_shader::native::fspx_program` reads, so the host builds that part and a container (`pipeline::create_compute_pieces`) and the compute path translates it. When `desc`'s root signature is one of ours, its blob goes in as one more entry, which sizes root constants (below, "Compute root constants").
* **0x1c8, graphics.** `desc` is a root signature pointer, then stage slots of 0x160 bytes from +0x08. A slot holds 16-byte (pointer, size) pairs: pair 0 a register image (0x17c to 0x1d8 bytes, starting `08d80540` or `00d80540`), pair 1 a blob that holds an input signature (element count, then rows with the semantic names, "POSITION", "COLOR", "TEXCOORD", as an `ISG1` part does), then up to three (code, metadata) pairs at pairs 2/3, 4/5 and 6/7, which of them filled varies. At slot+0x108 there is a block of host pointers, `0x0401000000000160` (the slot size), a 40-byte hash and `0x8000000000000000`. The metadata is the compute metadata with a 0x10-byte header, `u32 2, u32 size - 0xc, u32 (0x76 seen), u8 0x40, u8 first user-data dword, u8 count of 0x41 records, u8 0`, then the same 32-byte tagged records (0x41 resource, 0x42 view declaration, 0x43 hash). The slot layout is therefore known; what is not: which of the code pairs is the vertex shader, the pixel shader or a variant, how the register image maps to the stage records (`SPI_SHADER_*`, `SPI_PS_INPUT_*`, `DB_SHADER_CONTROL`), where a pixel shader's export patches are, and the graphics state (blend, rasterizer, formats), which is not in the description. Until the translator takes these pieces, `pipeline::create_unread_1c8` hands out a pipeline with no shaders and its draws are dropped.

**The graphics state is device method 0x1b8.** Found by `VICTORY_TRACE_MISSING=<bytes>` (every unwritten slot logs its first calls, `VICTORY_TRACE_MISSING_CALLS=n` more, with its arguments and the bytes behind pointers): the title calls device slot 0x1b8 about 42,000 times at start-up, `(this, base, count, records, iid, out)`, `base` a pipeline 0x1c8 made, `iid` the pipeline state's, and uses the result as the pipeline it binds (`VICTORY_TRACE_BIND=1` counts binds by kind). Each of the `count` (1 to 3) records is 83 dwords, a tag then the D3D12 structure of its kind: 0 `D3D12_DEPTH_STENCIL_DESC`, 1 `D3D12_RASTERIZER_DESC`, 2 `D3D12_BLEND_DESC` (tag 5 is rare and not understood). A record left out means D3D12's default. The register image (pair 0) holds no blend or depth state (it has `CB_COLOR_CONTROL` and the shader registers). Target formats are in no record: a draw takes them from the targets `OMSetRenderTargets` bound, and the topology from `IASetPrimitiveTopology`. `native::console_state` decodes the records into `native::state::Graphics` (`apply`, `graphics_state_for`), `variant.rs` is the device method, and `glue::pipe` makes a console pipeline again for each set of targets. Command lists have no Xbox-specific state methods (every slot the title calls is written), and the title writes no packets into list memory while our lists keep it on the call path. `VICTORY_TRACE_STREAM=1` shows that the stream pipelines (device 0x2b0, PC style) carry all their state, and `VICTORY_DUMP_STATE=1` dumps what the host pointers at the end of each 0x1c8 slot point at (not understood).

Labelling the code pairs (by scanning the code for `exp` and `v_interp` encodings, 12 graphics descriptions, `VICTORY_DUMP_DESC_DIR=<dir>` writes every piece to a file): pair 2/3 (`c0`) is the pixel shader (it has `v_interp`, and `exp` to mrt0 and others), pair 4/5 (`c1`) the vertex shader (`exp pos0` and `exp param`), and pair 6/7 (`c2`) a second vertex shader (more exports, larger: probably the variant that runs with a geometry stage or as a primitive shader). A slot with no `c0` is a pipeline without a pixel shader (depth only). So a description is a root signature and one slot per pipeline, the slots after the first being the next pipelines of an array the title keeps (as for compute, whose descriptions are 0x68 apart). What is still open is the vertex input mapping (the signature blob says which semantics, not which VGPRs), the pixel shader's export patch source, and the register image fields.

## Guessed graphics pipelines (`VICTORY_GUESS_GRAPHICS=1`)

Moved to [guessed-pipelines.md](guessed-pipelines.md), to keep this document under the repository's 512 KiB file limit.

## Whole-wave sections the simulation does not follow

The section emitter can reproduce register results. If it encounters a store, atomic, export,
barrier or another instruction it cannot safely treat as a register operation, translation stops
at that instruction's byte offset and names the opcode. This also covers atomics whose result
goes unused.

A whole-wave section (`emit::wave`, decision 0003) is simulated on the console's lanes, and a
value it leaves is lowered by the reduction or prefix it turns out to be. A value without such a
shape was refused as "a whole-wave section step the simulation does not follow". That text is
now followed by a colon and the first step of the section the simulation does not model: "an
EXEC write that is no constant", "a scalar ALU result", "an instruction that is no VALU
operation", "a v_readlane at a lane it does not know", "a VALU result in an SGPR", "a DPP step
with lanes off", "a DPP control it does not model", "an operand or result modifier", "a
v_permlane with computed lane selects" or "a VALU operation it does not model"; or, when it
models every step, "a value that is no reduction or prefix". The first step not modelled is a
hint, not proof: the value refused may not depend on it. `pipeline::pieces_tests::
the_host_refuses_a_whole_wave_section_naming_its_step` (`victory-gpu`) checks the refusal on the
native host's own path: the container made from the title's pieces, the host's options. The
story-load log of issue #110 (Series S) has three compute programs refused with the old message.
The simulator now follows a constant loaded by `s_mov_b32` inside the section. For example, a
signed minimum can use `INT_MAX` from an SGPR as its inactive-lane identity. Whether the three
logged programs use this pattern is unknown.
Both `v_permlane16_b32` and `v_permlanex16_b32` also use those tracked SGPR constants as lane
selectors. A selector with a runtime value still produces the computed-lane-select refusal.

An EXEC write inside a section is followed when it is a constant lane set. Those were `s_mov`s of
a constant only. `s_bfm_b32` and `s_bfm_b64` of two constant counts (`((1 << S0) - 1) << S1`) and
`s_bitreplicate_b64_b32` of a constant (bit `i` to bits `2i` and `2i + 1`) are one too
(`wave::exec_constant`). The title's prefix sums select rows with them:
- wave32 finishes the upper row of sixteen lanes under `s_bfm_b32 exec_lo, 16, 16`, adding lane 15
  through `v_permlanex16_b32`;
- wave64 does the upper row of each half under `s_bitreplicate_b64_b32 exec, 0xff00ff00`, then the
  upper half under `s_bfm_b64 exec, 32, 32`, adding lane 31.

The section stopped at those writes. Either the opcode was named, as with "s_bfm_b32 is not
supported" (a step that is no register operation is named by its opcode), or the values it left
were unknown and a later read was refused instead. An `s_bfm` or `s_bitreplicate` with a
non-constant operand is still refused there.

Over a 12,020-shader corpus (Series S boot to the menus, 27 November):
- 17 compute shaders now translate: 9 were refused as `s_bfm_b32`, 2 as `s_bitreplicate_b64_b32`,
  and 6 as "a lane mask holding lanes elsewhere read as data: written by a scalar instruction of
  the other width" (each has the wave64 section above);
- 1 is refused for another reason ("a lane-mask join of an untracked mask: data, at a join of
  several edges");
- no other output changes.

Tests:
- `emit::wave::tests::s_bfm_gives_exec_its_field_of_constant_counts`;
- `emit::lower::tests::a_wave32_prefix_sum_may_set_its_upper_row_with_s_bfm`;
- `split_wave_tests::a_wave32_prefix_sum_whose_upper_row_s_bfm_selects_runs` (`victory-gpu`, on
  Metal, with all 32 lanes and with lanes 20 and up off before the section);
- `split_wave_tests::a_wave64_prefix_sum_whose_rows_s_bitreplicate_and_s_bfm_select_runs`
  (`victory-gpu`, on Metal, across the two host waves of a console wave).

A `v_readlane_b32` inside a section that reloads an SGPR the program spilled to a VGPR lane
(`v_writelane_b32` on every path, `Lower::spill_slot`) is that SGPR, as outside a section, with no
lane read. The title's pixel programs reload one just before a reduction, and the section's shape
for it, a read of a constant lane, was refused there ("v_readlane_b32 of a constant lane in a
pixel program"; 8 pixel shaders in a 26,849-shader corpus, 27 November). Test:
`emit::gfx_refusal_tests::a_pixel_program_reads_back_a_spilled_sgpr_inside_a_whole_wave_section`.

The simulator keeps the original source lane of a VGPR value through a shuffle. A constant
`v_readlane_b32` of that value reads the original lane with `WaveReadLaneAt`, or through the
group-shared exchange when a console wave spans two host waves. Uniform values and whole-wave
reductions already have the same result in every lane and need no extra lane read.
That also holds when the read comes after the section: the G-buffer's pixel programs
end a whole-wave minimum by restoring EXEC, then read lane 31 of it in a second section or
outside one. That read was refused as "v_readlane_b32 of a constant lane in a pixel program"
(132 draws a frame in the G-buffer's warm log). A section's value shaped as a constant, a
reduction or one lane's value is now that value at any lane (`Lower::section_uniform`).
Test: `emit::gfx_refusal_tests::a_pixel_program_reads_a_lane_of_a_whole_wave_reduction_as_the_reduction`.

A section of `v_add_f16` steps (`Shape::Half`: the low halves summed, the high half that of
one console lane) was lowered only where a console wave is one host wave. Where the host splits
it into two, it was refused as "a 16-bit wave reduction across the host's waves". Now each host
wave's f32 sum is combined across the pair as other float sums are (`halves_reduce`, still one
rounding to f16). The high half's lane is read across them with `wide_read_lane`. A lane that is
elsewhere must give the identity there, but the exchange reads 0 for a lane that wrote nothing, so
it carries `x ^ ident` and is XORed back. Over a 12,020-shader corpus (Series S boot to the menus,
27 November) the 2 compute programs refused for it translate, and no other output changes.
`split_wave_tests::a_whole_wave_half_sum_reads_across_the_host_waves` (`victory-gpu`) runs the
title's form on Metal in groups of two console waves: 96.0 under lane 63's high half, and 60.0
with the identity's high half when lanes 40 and up are off.

A section of `v_mul_f32` or `v_mul_lo_u32` (plus `s_mul_i32`) steps is now followed: it is the
product of the lanes (`WaveActiveProduct`, identity `1.0` for `f32` or `1` for `u32`), lowered to
`waveActiveOp` with the product kind, and the two host waves of a console wave multiply their
results (`split_wave_tests::a_whole_wave_product_multiplies_both_halves` and
`split_wave_tests::whole_wave_const_uniform_prefixes_integer_products_and_readfirstlane_run_across_halves`
run them on Metal). For `f32`, the host multiplies in its own order, so the last bits may differ
from the console's; `u32` wrapping multiplication is exact. Prefix products are still refused.

Inside a whole-wave section, `v_cndmask_b32` also follows constant/uniform active-lane terms (for
example `v_cndmask_b32 vdst, 0, s_stride, s_mask`), idempotent reduction active-lane inputs, and
constant scalar lane-select masks (`s_mov_b32`/`s_mov_b64` of row or half bitmasks), while
`v_readfirstlane_b32` under a constant `EXEC` mask (inside or immediately after the section) reads
`exec.trailing_zeros()` (`#508`).

When a wave64 reduction combines its two 32-lane halves into only one lane of a VGPR (for example
through `v_readlane_b32` and `v_writelane_b32` into lane 63, or when only the upper half combines
with the lower half's `v_readlane_b32` result) and a constant-lane `v_readlane_b32` reads that lane
after the section (including after narrowing `EXEC`), `Section::lane_shapes` and
`Lower::section_lanes` evaluate that lane's reduction at the section site while keeping reads of
incomplete lanes refused (`NO_SHAPE`). The simulator also follows associative SALU combinations of
reduction terms (`s_add_u32`/`s_add_i32`, `s_min`/`s_max`, `s_or_b32`/`s_and_b32`/`s_xor_b32`),
`v_writelane_b32`, and `v_sub_co_u32`/`v_subrev_*` exclusive prefix differences (`#258`; tests:
`emit::wave::tests::wave64_single_lane_and_salu_reductions_lower_while_partial_lanes_stay_refused`
and `split_wave_tests::wave64_lane63_writelane_and_salu_or_reductions_run_on_the_gpu`).

## Groups whose lanes are not a multiple of 64 (wave32 host)

With `Options::wave32_host`, what crosses the two host waves of a console wave goes through the
`xchg` group-shared array (`lower/halves.rs`, `docs/metal-backend.md`). A group of 96 lanes has a
last console wave of 32 lanes: one host wave, no upper half, and nothing wrote that half's slots,
so its ballot's high dword, its reductions and lane reads took whatever an earlier exchange (or
nothing) left there. Now a slot no thread writes is not used: a ballot's missing half is 0, a
reduction is the lower half's alone (the console's lanes past the group are off, so a whole-wave
section adds the `v_cndmask` 0 they hold) and a lane read of a missing lane gives 0. Guess: the
console's `v_readlane` of a lane the group lacks reads whatever that lane's VGPR holds; 0 is ours.
`split_wave_tests::a_group_of_96_lanes_exchanges_nothing_with_the_lanes_it_lacks` (`victory-gpu`)
runs a ballot and a whole-wave sum in a 96-lane group on Metal.

`tile_wave_tests` (`victory-gpu`) runs the cross-lane forms of the title's tile classifier
(`tiled_lighting`, 8 x 8 threads a group, 54 x 30 groups) as programs of our own in dispatches of
4 x 3 groups with inputs that differ by group and by lane: `v_mbcnt` prefix counts and the first
lane of a mask picked by `s_ff1_i32_b64` of EXEC, `v_readfirstlane_b32` and `v_readlane_b32`
(lanes 0, 31, 32, 63) under part of EXEC, a whole-wave sum and an exclusive prefix sum in the
console compiler's steps (DPP adds, `v_permlanex16_b32`, EXEC written a half at a time), LDS
words gathered with `ds_or_b32`, `ds_add_u32`, `ds_max_u32` and `ds_min_u32` with no barrier, and
a switch made by narrowing EXEC (`v_cmpx_ne_u32` and `s_cbranch_execz`) followed by a guarded
rewrite. The programs store through a buffer view of a descriptor table: a program that reaches
title memory by address and has LDS is left out of the console flow (`console::eligible`), so the
tests of `split_wave_tests` that store with `global_store_dword` and use LDS run upstream's
lowering, not the console flow. All pass with the console flow; with `VICTORY_NO_CONSOLE_FLOW=1`
all but the first-lane read do (upstream's lowering gives each half its own first lane, whatever
EXEC holds).

## ExecuteIndirect on the native host

The prologue world load (frame ~2112) is the first place the title uses `ExecuteIndirect`. It creates five command signatures, each with one argument and no count buffer, and passes `max` 1 every time:

| Stride | Argument type | Record | Native host |
|---|---|---|---|
| 12 | 2, `DISPATCH` | `D3D12_DISPATCH_ARGUMENTS`: three group counts | `dispatchThreadgroupsWithIndirectBuffer` |
| 12 | 105, console single-pass dispatch | three group counts (guess, below) | as `DISPATCH` |
| 16 | 0, `DRAW` | `D3D12_DRAW_ARGUMENTS` | `drawPrimitives:indirectBuffer:` |
| 20 | 1, `DRAW_INDEXED` | `D3D12_DRAW_INDEXED_ARGUMENTS` | `drawIndexedPrimitives:...indirectBuffer:` |
| 12 | 10, `DISPATCH_MESH` | `D3D12_DISPATCH_MESH_ARGUMENTS`: three group counts | `drawMeshThreadgroupsWithIndirectBuffer` when its mesh pipeline is available (a described mesh stage of a stream pipeline, or a guessed mesh pipeline) |

The words the log prints after a dispatch's type (`[2, 1, 0, 0]`, `[105, 0, 60000, 0]`) are not part of its argument description; only root-constant, view and vertex-buffer arguments use them.

How it runs (`signature::command`, `native::glue::execute_indirect`): each of the `max` records becomes one draw or dispatch command whose counts are the title address `arguments + offset + i * stride`. At submission that address is resolved to its pool buffer like any other (`NativeHost::resolve`), and Metal reads the record on the GPU when the command runs, so records a culling pass writes earlier in the same submission are honoured, and nothing is copied on the CPU. D3D12's draw, indexed-draw and dispatch records are word for word Metal's `MTLDrawPrimitivesIndirectArguments`, `MTLDrawIndexedPrimitivesIndirectArguments` and `MTLDispatchThreadgroupsIndirectArguments`, and Metal's base vertex and base instance semantics are D3D12's (Metal adds the base instance to `instance_id` and D3D12 does not add it to `SV_InstanceID`; the converted shader corrects for that from the draw arguments it reads, below). The converted vertex shader reads the draw's own arguments from buffer 4 (`IRRuntimeDrawParams`), so an indirect draw binds the record itself there, which is what the converter runtime's indirect `IRRuntimeDrawPrimitives` does; direct draws keep writing their counts with `setVertexBytes`. An indexed record's start index counts from the bound index buffer's address. GPU tests: `victory-metal` `indirect_draws_read_their_records_from_title_memory` and `indirect_dispatch_reads_its_group_counts_from_title_memory`, and `victory-gpu` `an_indirect_dispatch_reads_a_record_written_earlier_on_the_gpu`.

Recorded as one command (2026-11-28). The title lock trace counted ~387 executions a second in a world, ~0.3 ms each, all under the `TITLE` lock. Recording each record as its own command copied the whole list state (root arguments, targets, vertex buffers) per record, and the submission then prepared each one again (root tables mirrored, arguments translated). Now an execution is one command (`NativeList::indirect_records`) holding the first record's address, the stride and `max`. At submission the host prepares it once and expands it into `max` draws or dispatches (`NativeHost::more_records`): the same preparation, each record's own address resolved, and the count index `i` for record `i`. The GPU work is the same: one draw or dispatch per record, in order, each gated by the count as before. If record 0's address cannot be resolved the whole execution is dropped (before, only that record was); a later record that cannot be resolved is dropped alone. Tests compare the batched path with the per-record one for several record shapes: `victory-gpu` `batched_indirect_dispatches_write_what_one_by_one_ones_do` (strides 12 and 16, no count and counts 0 to 4), `batched_indirect_mesh_dispatches_draw_what_one_by_one_ones_do` and `batched_indirect_rectangle_lists_draw_what_one_by_one_ones_do`.

A count buffer runs too. D3D12 runs `min(count, max)` records, the count read on the GPU when the work runs. Each record still becomes one command, which also names the count's title address and its own index `i` (`NativeList::dispatch_indirect_counted`, `draw_indirect_counted`). Before it runs, `victory-metal` encodes a one-thread kernel (`gfx.rs`, `GATE`) that copies the record into a small buffer of its own (Metal-tracked, so what reads it waits for the write), or writes zeros there when `i` is not below the count; the indirect command then reads that buffer. A zeroed record dispatches no groups and draws no vertices. Dispatches are gated in their own compute encoder, between memory barriers; draws in a compute pass encoded just before their render pass, ordered with the rest by the same fence. So a count written earlier in the same submission (a culling pass) is honoured, and the CPU never reads it. Tests: `victory-metal` `a_count_buffer_limits_the_indirect_draws_that_run` and `a_count_buffer_limits_the_indirect_dispatches_that_run`, `victory-gpu` `a_count_written_earlier_on_the_gpu_limits_the_indirect_dispatches`. An indirect command buffer was the other choice; the converted shaders' argument-buffer bindings make encoding them there larger than a gate per record.

The most groups a record may ask for. Metal runs whatever counts an indirect buffer holds. In a world run (Series S, 2026-11-27) the record of one plain dispatch (type 2, compute `0af6bb55602abf70`, 8 x 4 lanes a group) held `[510, 1182027346, 1314076063]` when the GPU read it: the first word written on the GPU earlier in the submission, the other two left over (float bits; the record is in memory the title reuses). That command buffer never ended, Metal never reported on it, and every command buffer behind it on its queue failed: this was the stop that ended world runs after two to four minutes (see "What a GPU time-out is" below). So every indirect dispatch goes through the gate, counted or not, and so does every indirect mesh dispatch; a record that asks for more than 2^22 groups in all (4,194,304) runs nothing. That limit is a guard of ours, not a console rule: it is D3D12's most for `DispatchMesh`, and far above what the title's records ask for (9,192 groups at most in these runs). It is not D3D12's 65,535 groups a dimension for a plain dispatch: other ports of this title report records of 67,440 to 115,200 x 1 x 1 on 2560x1440 targets (eight groups a tile; not measured here), and the D3D12 runtime neither drops nor clamps an oversized dispatch. Guess: on the console the record never holds such counts when the dispatch runs. Here it does because its writer is refused: compute `eee76bf6265f33bb` (16 x 16 lanes a group, 64-lane waves) begins by storing `[0, 1, 1]` (`buffer_store_dwordx3`) in 25 dispatch records 32 bytes apart, the ones the ray-traced passes run from (`0af6bb55602abf70`, `52f01bcb9deb1536`, `67662685792cf604`, `caa50df725bcb2cb`, 8 x 4 lanes a group), and is dropped ("a cross-lane operation between host waves in divergent code"). So those records keep what their memory held: zeros most frames (`[n, 0, 0]`: the pass does not run at all), leftovers when the title reuses the memory. `VICTORY_TRACE_RECORD_WRITERS=<those four hashes>` lists 88 compute programs that hold the records' buffer for unordered access, 13 of them dropped (nine for that reason). Indirect draws are gated too, counted or not: a record of more than 2^20 instances, or of more than 2^26 vertices (or indices) in all, draws nothing. In a world run on the 2026-11-28 preview (M5 Pro, Series S, `VICTORY_PASSES_PER_BUFFER=1`, `VICTORY_TRACE_COMMITS=1`) the one pass committed and never done was a render pass of one indirect draw (vertex `6adfc332b21374b3`, pixel `5d62a6c8f962e840`) whose record the GPU read as `[3, 864026624, 0, 0]`: three vertices, 864,026,624 instances (0x33800000, the float bits another record of that run held in its y and z). The GPU stayed at 100 % for it; the waits behind it timed out 5 s apart; the stop on SIGTERM waited its 23 s and left with 9 command buffers still in flight (`in_flight=15 left=9`), the kernel restarted the GPU 13 s later, and the driver kept 18.75 GB until a reboot. So a stop cannot give the memory back while the GPU still runs work that does not end; only not starting that work does. Guess: the limits are ours, no draw of the title's comes near them (D3D12 has none). Which program should have written the instance count is not known. Tests: `victory-metal` `an_indirect_dispatch_past_the_most_groups_runs_nothing` and `an_indirect_draw_past_the_most_instances_draws_nothing`, `victory-gpu` `an_indirect_mesh_dispatch_past_the_most_groups_draws_nothing`.

The type-105 records are not the ones that held leftovers: the first three of each pipeline held `[0, 0, 0]`, then `[0, 1, 1]` in title memory (`VICTORY_TRACE_DISPATCH_FLAGS=1`), three words as the guess below takes them.

Still dropped, logged once per signature ("indirect execution dropped"), except rectangle lists, logged once as "native host drops work: an indirect rectangle-list draw":

- Signatures with more than one argument: root constants, root views, vertex or index buffers changed per record. Their values are per record in GPU memory, so they cannot be read on the CPU at submission time. None seen yet.
- Mesh dispatches whose pipeline is undecoded, fails translation/conversion, or exceeds the output-storage limit (see below).
- Mesh dispatches (type 10) under a pipeline that is not a mesh pipeline, and draws of a mesh pipeline ("a mesh dispatch of a vertex pipeline", "a draw of a mesh pipeline"). A guessed pipeline whose vertex program exports primitives is a mesh pipeline (see the guessed-pipelines list); its type-10 records run as `drawMeshThreadgroupsWithIndirectBuffer`, counted ones gated like the rest. Test: `victory-gpu` `a_counted_indirect_mesh_dispatch_runs_only_the_records_below_the_count`.
- Indirect draws of guessed rectangle strips and indexed rectangle lists (topology 17) remain dropped. Described non-indexed rectangles now expand GPU records and shader outputs (see "Described pipeline rectangle-list draws complete their outputs"). The older guessed path draws instances of four vertices and still needs its own count mapping. The title's indexed signature (stride 20) is one (run 1 dropped it on this path, the only one an indexed record without a count buffer drops on); so are direct indexed rectangle lists, which the host also drops. First windowed run with this change (2026-11-27, Series S): the draw, dispatch and type-105 signatures ran, and only the mesh signature and the indexed rectangle-list draw dropped.

Guess: type 105 is not a D3D12 argument type. It is taken to be the console's single-pass dispatch, with the same three-word record as `DISPATCH` (its flags live in the signature, the title passes none); its stride, 12, fits that.

## Wine-route fixes ported to the native host (2026-11-26)

The native `run` path applies title patches immediately after mapping, while the
image is writable, before import finalization, TLS, DLL entry points or title
code. The watchdog sites are selected by the original BLAKE3 build identity;
all patches compare the original bytes and image bounds before writing. Output
size and its back-buffer pool check are an atomic group: a mismatch leaves both
unchanged. `NativeImage::finalize` supplies executable protections and flushes the
instruction cache afterwards. These are the Wine build's known 1.0.2.1 sites,
not a claim that the observed `+0x55e56f8` crash is conclusively diagnosed.

| Variable | Native behavior |
|---|---|
| `VICTORY_NO_HANG_WATCHDOG` | Defaults to `1` in both native `run` and the launcher. `0` preserves the watchdog. Each patched RVA is logged; unknown builds and byte mismatches are left alone. |
| `VICTORY_OUTPUT=WxH` | Optional: `1280x720`, `1664x936`, `1920x1080`, `2560x1440`, `3840x2160`. Changes title output, not window size. |
| `VICTORY_RENDER_SCALE` | Optional `0.5` through `1.0`, for the title's own upscaler; FidelityFX's scale is unchanged. The targets are made at that scale too (the largest render size, +0x94: otherwise the whole output on Series S, 2/3 of it on Series X), so `0.5` at 1280x720 renders and allocates 640x360 instead of rendering 853x480 into 1280x720 targets. |
| `VICTORY_UPSCALER` | Optional `6` (title's own) or `7` (FidelityFX). |
| `VICTORY_STEP_OVER=pool` | Off unless requested. Before title exception handlers, resume only a mapped-image breakpoint whose bytes are `int3; xor r,r`, including matching REX register extensions. Advance only RIP; the xor produces the title's NULL return. Reports the first three and powers of two. A caller that cannot accept NULL may still fail. |
| `VICTORY_REPORT_HDR=1` | Default off. Report enabled (`1`) and, for non-null info, write `[0.0,1600.0,1000.0]`. These are fixed Wine-route luminance values, not measured display capabilities. |
| `VICTORY_MESH_OVER_LIMIT=1` | Default guard refuses mesh outputs above 32,768 bytes before conversion, warning and counting the refusal, by Metal's own count ("Mesh programs over Metal's output limit" below). `1` bypasses only this first guard: the pipeline builder and Metal itself still refuse such a pipeline. |
| `VICTORY_MESH_FIT=0` | Default on: a linked mesh program over the limit is made to fit (outputs reordered, then drawn in four passes). `0` leaves it as linked, so it is refused as before; for comparing pictures. |
| `VICTORY_RECT_STAGE_IN=0` | Default on: a described pipeline's rectangle list whose vertex shader takes stage-in attributes is drawn as strip instances ("Described rectangle lists with stage-in attributes" below). `0` refuses such a pipeline as before (`rectangle output expansion of stage-in vertex attributes is not supported (VICTORY_RECT_STAGE_IN=0)`); for comparing pictures. |
| `VICTORY_GFX_PAGE_TABLE=0` | Default on: a described graphics pipeline whose vertex or pixel shader reads title memory at computed addresses is given the page table, as compute, mesh and guessed pipelines are. `0` refuses it as before (`reads title memory through the page table in a graphics pipeline`); for comparing pictures. |

HDR presentation recognizes an `R10G10B10A2_UNORM` source only with the HDR switch
on. The drawable worker selects `BGR10A2Unorm`, `itur_2100_PQ` and
`wantsExtendedDynamicRangeContent`, preserving PQ values through the copy shader,
as in [Apple's direct color-space presentation guidance](https://developer.apple.com/documentation/metal/using-color-spaces-to-display-hdr-content).
Layer changes are serialized with drawable acquisition; stale SDR/HDR drawables
are discarded if the source changes while acquisition is pending. SDR restores
the layer's original settings. Other formats keep SDR behavior. There is no
custom tone mapper or display-capability negotiation; the existing BGRA8 frame
capture returns no image for HDR rather than treating packed 10-bit data as BGRA8.

Native mesh-stage creation and mesh dispatch are still absent (`gfx.rs` uses a
vertex/fragment pipeline descriptor; native glue requires a vertex stage). The
new guard measures and rejects oversized translated mesh stages, but bypassing
it does not make those pre-existing unsupported mesh pipelines render.

`run-native.sh` inherits exported `VICTORY_*` variables directly. No game was run
for this port; build and synthetic regressions cannot establish visual correctness
or whether it prevents the three-minute crash.


## Native mesh pipelines (known containers; raw 0x1c8 layout still open)

The native host now accepts a mesh producer and its paired pixel shader from a pipeline
stream (console subobject 24 = mesh, 2 = pixel). `native::ms_io` already decodes the
container's FSSM stage registers: mesh slot 0x48, output semantics at stage-data +0xc8
(count +0x188), clip/cull control +0x194, and the packed thread/vertex/primitive/topology
fields at +0x448. This path is reused, not inferred from IA topology. Linked translation
explicitly selects the mesh and pixel hardware stages. A synthetic FSSM pair tests the
register decoding, pairing, channel pruning and depth-only output removal.

Before conversion, mesh and pixel containers are translated together with the native
wave32 and zero-copy options. Arbitrary outputs/channels the emitted pixel shader never
reads are removed; system outputs remain. A depth-only pipeline removes all arbitrary
outputs. This is the Wine route's `LINK_MESH_OUTPUTS=all` policy, always enabled for native
mesh. The Metal layout is measured **after** linking, and a program over Metal's 32,768
bytes is then made to fit ("Mesh programs over Metal's output limit" below). An unknown
footprint, or one still above 32,768 bytes, is refused before creating a Metal pipeline.
Exactly 32,768 bytes is accepted. Limit warnings occur once per source mesh shader, and each
refused dispatch is counted.

### Mesh programs over Metal's output limit

**The limit.** Metal refuses a mesh pipeline at creation with "Total mesh size (N) exceeds the
maximum mesh size allowed (32768)". Apple's Metal Feature Set Tables do not list this limit
(their mesh rows are the thread groups per grid, the 16,384-byte payload and 124 scalar inputs
to a fragment function; a mesh vertex of more scalars is refused with "Mesh unique scalar count
of N exceeds limit of 124"). Measured on an M4 Pro, macOS 27.0.1, by handing Metal mesh
pipelines of our own shaders (`crates/victory-metal/examples/mesh_pair.rs` and a small Swift
tool that calls `makeRenderPipelineState`): 32,768 bytes builds; 33,280, 34,816, 36,864, 40,960
and 65,536 bytes all fail at creation with that text, as do the title's linked programs (33,792
to 39,424 bytes). Nothing over the limit can be drawn here, so nothing can hang. The size is
the **declared** one: a shader that declares 128 vertices and calls `SetMeshOutputCounts(3, 1)`
is counted as 128, with any fragment function. A contributor's M5 Max (macOS 26.5) is reported
to build such pipelines; that is not checked here, and the host keeps 32,768 on every Mac: a
program that fits it fits anywhere, and the only cost where a GPU would take more is the four
passes below for the few programs that need them.

**What Metal counts** (`victory_shader::emit::mesh_footprint`, numbers checked against the size
in Metal's error text):

* a vertex is its clip and cull distances (4 bytes each), then its position (16 bytes at the
  next multiple of 16), then every other output in the order the signature's **elements** are
  declared (the order of `PSV0` and the DXIL metadata; not the register order `OSG1` is sorted
  by, which the earlier measure used), each at the next multiple of its own size: a `float3` is
  12 bytes at a multiple of 12. The distances are counted a second time there, as the element
  that declares them;
* the declared vertex count is rounded up to a multiple of 4 (129 vertices count as 132);
* a primitive is its per-primitive outputs laid out the same way; its indices are free.

**Fitting** (`victory_shader::emit::translate_fitted`, used by `Shader::native_linked`), in this
order, stopping at the first step that fits:

1. *As linked.* A program within the limit is exactly what `translate_linked` makes, byte for
   byte: nothing changes for the pipelines that already drew.
2. *Reordered.* The vertex outputs are declared in the order that takes the least storage
   (`tightest_order`, an exact search): `float3 float float3 float` takes 48 bytes, `float
   float float3 float3` 32. The stages link by semantic, so the pixel program is untouched, and
   every output and store is the same; only the element numbers differ.
3. *Split in four passes* (`MeshSplit`). Each pass leaves out a different block of `excluded`
   vertices (pass n the vertices `n * excluded` and up) and declares that many fewer. A
   triangle has three corners, so at least one of the four blocks holds none of them: it is
   drawn by the first such pass and culled in the others (all corners 0, as the program's own
   culled primitives). Every lane computes its vertex as always, in every pass; only where it
   is stored (vertices after the block move down) and which primitives are emitted differ. The
   four passes are four mesh functions of one pipeline (`MeshPipelineDesc::more`); a mesh draw
   runs them one after the other with the same groups, arguments and targets, direct or
   indirect. `excluded` is the least that fits, counted in Metal's fours.

A program too large even for that (more than 32,768 bytes for three quarters of its vertices:
341 bytes a vertex at 128) stays refused, with its size. Guessed pipelines' mesh-style vertex
programs are not linked and so not fitted.

Each pair of a mesh and a pixel container has its own translation (the kept outputs, their
order and the passes depend on what the pixel program reads); the pipeline library keys a
pipeline by the DXIL of all its passes.

The passes draw the same triangles, each once, but not in the program's order: within one
dispatch all groups run pass 0, then all pass 1. A pass with depth testing draws the same
picture; blending that depends on the order of overlapping triangles of one dispatch would not.

On the containers earlier runs kept and the 737 mesh + pixel pairs their logs name
(`victory translate --mesh-pairs <pairs> <containers>`): 711 fit as linked, 22 fit reordered
(260 to 308 bytes a vertex as declared, 220 to 248 reordered), 4 are split (two 4-layer
programs with four clip distances, 260 and 264 bytes a vertex in any order: passes of 124
vertices), none is left over the limit.

Without the game: `victory translate --mesh-pairs <file> <folder of kept containers>` links and
fits each `mesh pixel` pair of container hashes in the file (a run's `first bind` log lines
name a pipeline's stages) and prints the outcome and the outputs in element order;
`VICTORY_MESH_PAIRS_OUT=<dir>` also writes the DXIL of every pass and of the pixel program.
`cargo run -p victory-metal --example mesh_pair -- <mesh.dxil> [<pixel.dxil>]` builds such a
pair as a pipeline through the backend, or with `--dump <prefix>` writes the converted Metal
libraries to hand to Metal directly (the files of `VICTORY_DUMP_MESH_PAIRS`).
`VICTORY_LIST_DXIL=1` adds a hash of each translation's DXIL to `victory translate --list`,
to compare two builds over the same containers.

Log and counters: `mesh outputs over Metal's limit: declared in a tighter order` /
`... reordered and drawn in passes` once per pair (info, with the bytes before and after), and
`mesh_split_drawn` in the periodic `native draws so far` line (dispatches drawn in passes;
they are in `mesh_drawn` too).

`victory-metal` creates `MTLMeshRenderPipelineDescriptor` with the same colour formats,
blend/write masks, depth/stencil, raster, culling, viewport and scissor handling as vertex
pipelines. Mesh and fragment arguments use their own top-level buffer at slot 2, resource
and sampler heaps at slots 0/1, and dispatch arguments at slot 4. Page-table buffers are
made resident for the mesh stage. Optional converted amplification DXIL creates an object
function and may supply a separate root block. The converter's version-1 mesh and
amplification reflection supplies the entry name, threadgroup dimensions, output maxima,
topology and payload size; reflection is stored with the metallib in its own cache format.
The ABI follows [Apple's reflection model](https://github.com/apple/game-porting-toolkit/blob/main/docs/metal-shader-converter/reflection.md).

Direct `DispatchMesh(x,y,z)` preserves all three dimensions. `DispatchMeshX` uses `(x,1,1)`
or the indirect title address when supplied; unknown flags and external console payloads
are explicitly refused. `ExecuteIndirect` type 10 uses the same record-address path as
other indirect operations. It resolves the complete 12-byte record at submission, then
Metal reads it at execution, preserving preceding GPU writes. Mesh commands snapshot the
graphics roots/targets and ignore stale IA vertex/index state. Resource lifetimes and pass
ordering are the existing native command-list machinery.

The periodic `native draws so far` line replaces `mesh`/`mesh_indirect` dropped counts with
`mesh_drawn`, `mesh_refused_over_limit`, `mesh_refused_conversion`, and
`mesh_refused_no_pipeline`. As with the existing `encoded` counter, `mesh_drawn` means
handed to the native list; it does not certify successful GPU completion. Submission-time
unmapped-memory/root/target failures retain their existing diagnostics.

**Remaining gap:** the unlabelled 0x1c8 register image is not the FSSM stage-data record.
The available source documents only its fixed-function offsets, not the mesh-stage map.
Slots without a vertex producer still become `Pipe::Skipped`, and mesh dispatches using
those slots count as `mesh_refused_no_pipeline`. No guessed threadgroup/output limits have
been invented. Console amplification programs are not translated by `victory-shader` and
are refused explicitly; optional object functions are supported for already-converted
DXIL through the backend. Root-changing indirect signatures remain unsupported. Count buffers also gate type-10
mesh records through the upstream GPU gate, using their three-word dispatch layout. This work does not establish that the game world renders.

Tests: `cargo test -p victory-shader mesh` is CPU-only. `victory-metal --test mesh` exercises
our HLSL mesh/fragment pair, direct and indirect draws, optional amplification payloads,
root constants and both residency modes. `victory-gpu an_indirect_mesh` checks an aliased
title-memory record written by a preceding GPU copy and graphics-state snapshotting.

The initial mesh smoke tests accidentally inherited `Cull::Back` and clockwise front
faces, while `tri_ms` emits a counterclockwise triangle. The vertex smoke tests explicitly
disabled culling. Both mesh smoke tests now do the same. `mesh_culling_matches_winding`
reproduces the old all-clear result with back/CW and checks all six culling/winding
combinations. This is the leading explanation for the GPU's completed-but-empty draw;
the corrected pixel tests still need a run outside the GPU-less agent sandbox.

Independent diagnostics in `--test mesh` separate execution from rasterization:

- `mesh_uav_proves_execution_without_rasterization`: a mesh with zero output primitives
  writes 256 distinct words (32 lanes in each of 2x2x2 groups) through a root UAV. Tests
  zero groups, direct dispatch and an indirect record populated by a preceding GPU copy.
- `mesh_fullscreen_constant_fragment_without_stage_in`: a position-only full-screen
  triangle and constant red fragment, no resources or user varyings, culling off; checks
  an explicit viewport and the default viewport.
- `mesh_triangle_direct_and_indirect_read_title_memory` and the separate
  `mesh_triangle_amplified_direct_and_indirect_read_title_memory`: the original linked
  color/roots and amplification payload checks. Each test covers both residency modes.

Apple's MSC 4.0 beta 3 headers match our 32-byte mesh and 20-byte amplification reflection
layouts, stage IDs 5/6, and reflection version 1. The release-info functions return `bool`;
their FFI declarations now match. Native mesh grids go through Metal's mesh draw commands,
with roots at slot 2 and resource/sampler heaps at 0/1 for each consuming stage. The draw
arguments/uniforms at 4/5 in Apple's geometry/tessellation emulation helpers are not native
mesh dispatch parameters; the redundant mesh/object slot-4 bindings have been removed.
The converted fixture has a primitive count of 1, triangle indices 0/1/2, and matching
`user(texcoord0)` mesh/fragment interfaces. Rasterization and sample-count descriptor
defaults are enabled and 1. The depth-state guard is preserved.

Use the unpacked **universal** library for both architectures (no Apple files are vendored):

```sh
export VICTORY_MSC_DYLIB=<folder>/MetalShaderConverter.pkg/Payload/usr/local/lib/libmetalirconverter.dylib
export MTL_DEBUG_LAYER=1 MTL_SHADER_VALIDATION=1
cargo test -j6 --release --target aarch64-apple-darwin -p victory-metal --test mesh -- --nocapture --test-threads=1
cargo test -j6 --release --target x86_64-apple-darwin -p victory-metal --test mesh -- --nocapture --test-threads=1
cargo test -j6 --release --target aarch64-apple-darwin -p victory-gpu an_indirect_mesh -- --nocapture --test-threads=1
```

The tests honor `VICTORY_MSC_DYLIB` and otherwise use the installed default; without either,
they skip. Use arm64 for `victory-gpu` (its broader test harness has a known Rosetta crash).
The converter-only reflection/fixture test and ABI layout test run without a GPU on both
architectures. These diagnostics use synthetic HLSL, compiled fixtures and test-only output;
they add no runtime diagnostic switch. The game was not launched.

## Native shader translation without a GPU

On macOS, `victory translate --list --jobs 4 /path/to/shaders.rpf` now runs
the translator directly with the native host's `wave32_host` and
`zero_copy_memory` options. It reads containers and SGD5 records using the
existing scanner, deduplicates complete containers by BLAKE3, and prints
outcomes and totals by reason. It does not open Metal, validate DXIL, create
pipelines, execute title code, or populate the runtime cache. `--validate`,
`--pipelines`, and `--cache` still require the Windows path. Archive containers
carry metadata that runtime-inferred graphics containers do not, so archive
counts are not a measurement of the graphics refusals in a native run.

The wave64 lowering now follows the console control flow for eligible compute
groups of at most 64 threads on a 32-lane host. Both halves take the same
wave-wide branches; EXEC guards vector effects, while scalar lane reads and
writes still execute. This permits group-shared exchanges inside console
branches and loops and orders LDS accesses between the halves. Mask phis retain
their values even for lanes outside EXEC, and saveexec's SCC tests the new EXEC.
Named lane accesses outside recognized whole-wave sections select this path
before lowering; other unsupported mask/whole-wave patterns retry through it.
Recognized reductions retain their existing optimized path. This ports the
approach and conservative exclusions of Wine-route PR #439: it does not permit
divergent group barriers across several console waves, forward permutes, or
the excluded combinations of title-memory reads and LDS/whole-wave sections.
Those exclusions need further evidence before expansion. RDNA2 backward
permutes (`ds_bpermute_b32`) operate within each 32-lane half, without exchanges.
General vertex/pixel cross-lane operations remain limited by the host's
unproven lane correspondence beyond a pixel quad.

Descriptor tracking folds scalar integer construction when its operands are
proven constants and preserves loaded descriptors through exact bit identities
(`and -1`, `or 0`, `xor 0`). A sampler constructed entirely this way uses the
existing static-sampler path. A real edit to a loaded texture descriptor or a
sampler word dependent on a runtime value remains refused; substituting the
original host view or a fixed sampler would change its meaning.

`s_absdiff_i32` uses wrapping 32-bit subtraction followed by signed absolute
value, with SCC set for a nonzero result. `v_ldexp_f32` adjusts the float's
exponent using integer operations, avoiding an overflowing intermediate
`exp2`; it handles signed zeros, infinities, NaNs and extreme signed exponents.
Like the surrounding f32 lowering, it assumes input/output denormals flush to
zero. This is a mode assumption, not newly decoded title MODE state; other
denormal modes remain unmodeled. The instruction rules and 32-lane backward
permute scope follow the [AMD RDNA2 ISA](https://docs.amd.com/v/u/en-US/rdna2-shader-instruction-set-architecture).
Hand-assembled shader tests exercise translation only, without a GPU.

Queue signals now always enter the existing held-action FIFO, even on an empty
queue, and stay there if backend submission fails. A failed submission cannot
discard the signal or allow later work on that queue to overtake it. The
scheduler regression uses a fake executor and verifies retry, producer/consumer
order and progress on independent queues. Fence diagnostics say "requested"
rather than "queued": their timer starts at the title request, which may still
be behind an unsatisfied CPU-side memory wait. This fixes a lost-signal error
path; it does not establish that this error path caused the observed crash.
## `DispatchX` with thread counts

`DispatchX(x, y, z, flags)` (list slot 0x270) is how the title's ray-tracing builder runs its node writers. The host ignored the flags and ran `x * y * z` groups. With flag 0x20 the counts are threads, not groups: a dispatch for 45 nodes of a 64-lane program ran 45 groups, 2,880 lanes, and wrote 2,835 empty nodes (child pointers -1, infinite boxes) past the acceleration structure, over whatever the title had mapped after it: texture chunks and the CPU structures of drawables. That was the crash on the way into the prologue (Series S, about 141 s in, frame ~1860: image+0x55ceb22, or the fatal-error path at image+0x55e56f8).

What was measured (Series S, headless, 2026-11-27):

- The two writers (compute `28918b7150a7aad5` and `caa78b8ca62bc3d6`, 64 lanes a group) are always dispatched with flags 0x20 and `x` = 45, 3, 51, 27, 38, ... . A third shader (`4ddd6f9702fab2a7`, 32 lanes a group) always gets 0x8020 and 1 x 1 x 1. No other flags value occurs.
- `x` is a node count: in one structure, the second writer's region starts exactly `x * 128` bytes after the first's (128 bytes a node).
- Both writers count their nodes with `s_bcnt1_i32_b64 exec` at entry, so run as whole groups they would each count 64.
- Dropping the two writers' dispatches alone removes the crash (two full 320 s runs); dropping a third builder shader instead does not.

Guess: the flags are the GPU's dispatch initiator bits as AMD's register headers name them, 0x20 `USE_THREAD_DIMENSIONS` and 0x8000 `CS_W32_EN`. The second fits: the one shader dispatched with it is the one built for 32-lane waves. Guess: the console's lanes past the counts exist with EXEC off, they are not missing. The writers force EXEC on for their whole-wave sums and mask the operand with the EXEC they saved, which is what the compiler does for lanes that are off.

How it runs now (`list::dispatch_x`, `native::glue::dispatch_threads`):

1. The pipeline's shader is translated a second time with `Options::thread_counts` (`pipeline::native_threads`), at the first such dispatch, and cached on disk like any translation. Its host pipeline is kept by title pipeline (`Title::thread_pipes`). The first translation let the container go (keeping every compute shader's would hold 121 MB for the three that need it), so the second reads it again from title memory, where the title last held it when it made a pipeline of it, and uses it only if it still hashes to the shader. Guess: the title keeps its shader containers where they were; in the runs so far it did.
2. The host dispatches `ceil(count / group size)` groups in each dimension and passes the three counts in user-data dwords after the root signature's own (`emit::DISPATCH_THREADS`, filled in `NativeHost::translated_args`).
3. In the translation, EXEC on entry is a lane mask of its own instead of "every lane" (`ir::Program::thread_counts`, `structure::masks_in_order`). The lane's bit is `group id * group size + thread id < count`, for each dimension with more than one lane a group (`Lower::launched`). Every host thread still runs, so whole-wave sections and the exchange between the two host waves of a console wave (`lower/halves.rs`) see all 64 lanes; lanes past the counts store nothing and are off in ballots.

Limits:

- If there is no second translation (refused, or the container is gone or changed), the shader is logged as refused ("compute <hash> by thread counts") and the dispatch is dropped and logged once ("a dispatch of thread counts without a host compute pipeline"): run as groups it would write over other memory.
- A compute pipeline made of pieces (device method 0x218) cannot be translated again: the host put its container together, so the title holds it nowhere. None of Grand Theft Auto VI's dispatches of thread counts is of one.
- The D3D12 host (Windows) still runs the counts as groups and logs that once. It needs the same translation.
- `ExecuteIndirect` has no flags argument. A type-105 record's counts are run as groups (the guess above in "ExecuteIndirect on the native host"); whether the console ever takes them as threads is not known.
- Other flag bits are ignored. `VICTORY_TRACE_DISPATCH_FLAGS=1` logs each flags value once, with its unknown bits.

Tests: `split_wave_tests::a_dispatch_of_thread_counts_starts_the_lanes_past_them_off`, `a_dispatch_of_thread_counts_in_32_lane_waves` and `a_whole_wave_sum_under_thread_counts_leaves_out_the_lanes_past_them` run our own programs on Metal (`victory-gpu`); `structure::tests::exec_on_entry_is_a_lane_mask_under_thread_counts` and `lower::tests::a_program_for_thread_counts_reads_the_count_of_each_dimension_with_lanes` need no GPU (`victory-shader`), nor do `pipeline::pieces_tests::a_compute_shader_is_translated_again_for_thread_counts` and `list::tests::dispatch_x_flags_say_when_the_counts_are_threads` (`victory-gpu`).

## G-buffer and upscale pipelines refused (guessed path)

A census of the world's frames found the G-buffer (1280x720, DXGI 29/28/34, six and three targets
with D32S8) 1-11% non-black, with about 700 of its 1,600-1,900 draws a frame dropped. Three causes
are fixed here:

- **Extra parameters beside a `HALF` of their index.** A pixel shader that reads a `TEXCOORD<n>` its
  vertex shader does not write gets the vertex shader translated again with that parameter added
  (`Options::extra_params`, undefined values). The check for one already there matched any element
  of index n, so a `HALF<n>` (the low or high half of parameter n / 2, "16-bit parameters of guessed
  pipelines") hid it, the parameter was never added, and the converter refused the pipeline:
  "Fragment input(s) `user(texcoord8)` ... not written by vertex shader" (five pipelines, about 219
  dropped draws a frame). The check is by name now.
- **Root constants of a guessed pixel program.** The metadata record of root constants names only
  their first user SGPR. Like compute's (`constants_to_the_end`), root constants that are a pixel
  program's last user data reach its user SGPR count, which the register image gives ("Pixel user
  SGPRs" above). Without an image that gives it, the guess: they take the SGPRs after them that
  it reads on entry, up to one that only reaches M0
  (the primitive mask, which follows the user SGPRs). Observed: the upscale program (pixel
  `41e09588771fe7a0`, which writes the 1920x1080 DXGI 10 target that tonemapping and present read)
  reads b500 as s9 to s12 and interpolates nothing; s10 to s12 were refused as "a hardware SGPR
  input". When the program reads a primitive mask, the constants reach up to it, also past
  SGPRs the program writes before reading (two G-buffer programs read b500 as s10 to s14, the mask in
  s15, s13 read on entry). That guess stops at an SGPR the program leaves unread: the Series X
  upscale program (`effdd754ccbf3efd`) reads its b500 as s9, s10 and s12, so s12 stayed "a
  hardware SGPR input" until the image's count (13) was used.
- **Descriptor dwords swapped by XORs.** The title's compiler swaps SGPRs in three XORs (`a ^= b;
  b ^= a; a ^= b`, in 32 and 64 bits, `vcc` as the other register too), descriptor dwords included.
  The tracer follows a value through `s_xor_b32/b64 d, x, y` when `x` is an XOR of `a` and `b` and
  `y` holds what one of them does: `d` is the other (`Tracer::xor_undone`). Four vertex programs
  refused as "a descriptor neither loaded nor built" or "outside the heaps" get past their
  descriptors; three now stop at "a lane mask read as data", one at a lane-mask join.

### The G-buffer's mesh draws dispatch no groups: their culling shaders were refused (#182)

Measured on a warm Series S run (M5 Pro), with `VICTORY_TRACE_CONTENT=<dir>,<s>,29` (the draws into
the G-buffer's sRGB target): of 600 G-buffer draws traced, 578 were `ExecuteIndirect` mesh dispatches
and 22 indexed indirect draws, and every record read, when it was encoded, a group count of
`[0, 1, 1]` (an instance count of 0 for the indexed ones). The G-buffer stayed 0.000 non-black in
every dump, also with `VICTORY_DEBUG_NO_DEPTH=1`: the draws were encoded, but no mesh group ran.

The records (32 bytes each, 32 KiB) are written on the GPU. One compute shader (`e85d0ba6846a5b5e`)
starts each frame's records as `[0, 1, 1]`, and six culling shaders then count the visible groups
into them, in three pairs over the same buffers: `b30937e9de066fa9` with `4e2edbd69fe414f1`,
`5833c0c20c5bec9b` with `f44473ebe75e0047`, `ff826810673a0198` with `898d9c1a5605ad81`. All six
were refused, so their dispatches were dropped and every count stayed 0.

- The first of each pair (an occlusion test: `image_gather4_l` of a depth pyramid) was refused as "a
  gather at a level that may not be whole". The level is whole: `ceil(log2(...)) - 1`, clamped at 0,
  minus 1, clamped at 0, then `v_cmpx_le_i32` and a `v_mov_b32` of another whole level. But those
  writes are guarded, and `Lower::whole` also asked the value each one keeps where it is skipped to be
  whole: here an unrelated product, kept only in lanes that never reach the gathers. `whole` now takes
  the gather's site and looks at a guarded write's kept value only when a lane that runs the gather may
  have skipped the write (`avoids`). Every step it follows is the lane's own, and a lane that reads
  the value at the gather went through the write's block. All three translate. In game they run, and
  the first non-zero group counts appear (`[1, 1, 1]`, `[5, 1, 1]`, `[24, 1, 1]`). Test:
  `sample_tests::gathers_at_a_level_whole_in_the_lanes_that_gather_translate`.
- The second of each pair was refused as "a cross-lane operation between host waves in divergent
  code". Each is a group of 128 threads (two console waves, so not the lockstep fallback) that ORs a
  flag over its wave (a whole-wave section: `s_or_saveexec_b64 -1`, DPP, `v_permlanex16_b32`,
  `v_readlane_b32` of lane 0). It then reads lane 63 with EXEC set to lane 0 alone, ORs the result
  into LDS word 0, and reads it back after the title's own `s_barrier`. Those reads cross the host
  waves, so they need group barriers, which went only in blocks every thread runs once. This block
  is reached by uniform branches, and a culled wave ends early (`s_cbranch_scc1` to `s_endpgm`). But
  the title's barrier in the same block already needs every live wave there together (the console's
  waits for each wave that has not ended, and the host's group barrier for it relies on the same).
  So a block outside any loop that holds one of the title's `s_barrier`s is now an exchange site too
  (`barrier_blocks`). All three translate. Over the same 3,338 dumped containers, four more compute
  shaders translate and no other outcome changes. Test, on the GPU:
  `split_wave_tests::a_whole_wave_or_one_lane_puts_in_lds_reaches_the_group_at_its_barrier` (a
  synthetic program of the culler's shape, the second console wave ending early, flags in both host
  halves). Not a block reached past a branch on an SCC computed from a `v_readfirstlane`
  (`split_scc`), which `wave_blocks` already excludes: the console wave takes such a branch whole,
  so a title may put one before its barrier, but each host wave reads its own first lane, so one
  half could skip the block while the other waits at the exchange's group barrier, a hang (test
  `wave32_tests::a_barrier_block_behind_a_first_lane_branch_is_no_exchange_site`). Once the first
  lane read is the console wave's (#254), the exclusion is only conservative for compute. But the
  culling shaders branch exactly this way: after the title's barrier, every lane reads LDS word 0
  (the group flag) and the branch is on its first lane. A first lane read of a `ds_read_b32`
  therefore splits nothing when its address is a constant, it runs in one known barrier phase n ≥ 1
  (after the title's n-th `s_barrier` on every path: `barrier_phases`, a bit set per block, any
  where a loop holds a barrier), and no LDS write of the program that can run in phase n, on any
  path, can touch the word. Atomics, `ds_append` and `ds_consume` count as writes (the last two at
  no known address; a split wave refuses them first anyway), and one at constant bytes elsewhere is
  fine. A group barrier's k-th instance pairs every live wave's k-th `s_barrier`, whichever
  instruction it is, so a write of another phase is ordered against the read, and a wave that leaves
  the read's path (or passes a barrier instruction of its own) still has its phase-n writes checked.
  A wave that ends early writes nothing more, and the console's barrier does not wait for it;
  whatever it wrote before ending is in some phase and checked the same way (`barrier_reads`; test
  `wave32_tests::a_barrier_block_behind_a_branch_on_an_lds_word_read_after_a_barrier`: accepted with
  a write to another word or to the word in an earlier phase; refused with a write or an atomic to
  the word in the read's phase, before or after the read, or on another wave's path that ends). Over
  the 4,129 refused compute and graphics containers of a boot run (Series S, offline, both with and
  without thread counts), `4e2edbd69fe414f1` and `f44473ebe75e0047` now translate and nothing else
  changes; `898d9c1a5605ad81` stays refused, as two LDS writes at computed addresses can run in its
  read's phase.

`VICTORY_TRACE_TARGETS=1` cannot show this: an indirect draw counts as drawn when it is encoded,
whatever the GPU later reads as its count.

## Heap buffer views not linear in one pool (#258)

A buffer view in a descriptor heap is written as a view of the pool buffer that holds its range
(`NativeHost::mirror`, through `PoolTable::resolve`), which needs the range to be one linear run
of one pool. The title maps its physical pages one 64 KiB page at a time, often in descending pool
order, so a large buffer is seldom one run. Such a view used to be written as the null view, and
the shader read zeros through it (the "a descriptor was not mirrored ... is not in a mapped pool"
lines, about 500 to 3,000 a run).

The culling shaders of the world's G-buffer read their instances that way. With
`VICTORY_TRACE_DISPATCH_INPUTS` (a local diagnostic) on culler `ff826810673a0198`, its root constants
`[32, 17]` name heap entry 17, a buffer of 182,452,224 bytes (174 MB) the title had filled (a third
of its first 64 KiB non-zero). The host nulled it, so the culler read all-zero instances. Heap entry
9936 (52 MB) was nulled too.

Title memory is mapped at its own addresses in this process. A view whose range the title maps
without a gap, but not as one run of a pool, now wraps those addresses (`NativeHost::title_alias`:
the backend's `wrap_title_memory` over whole 16 KiB host pages, the alignment the no-copy wrap
needs). The wrap is an allocation the heap entry names, so it is resident as the pool buffers are,
with residency sets or by per-encoder naming (`heap_entry`). A wrap is reused while the mappings
under it are the same (`PoolTable::signature`, a hash of the mappings the range crosses), made
again when they change. Every wrap a heap entry shows stays in that cache, with 64 others at most,
and the wraps over a released pool's pages are dropped from it (the heap entries that show one keep
it alive themselves). Dropping the whole cache at each pool release, as the first version did, made
a new wrap of the same range each time the entry was mirrored again, while the old ones stayed
alive in heap entries and work in flight: in the 80 s after the world loaded, the 174 MiB view was
wrapped 5 times with the same signature, the 50 MiB one 10 times and a 24 MiB one 17 times (the
log stops at 32), and that run ended in GPU timeouts and an out-of-memory error. A view with a real gap (part of its range not
mapped) stays the null view, logged at info level (`a buffer view over title memory with a gap
stays the null view`, first 64). Test: `tests::a_buffer_view_across_title_pages_out_of_pool_order_reads_the_title_mapping`.
Two title pages, mapped for real at a title address from pool pages 2 then 1, hold 64 words across
the page boundary. A compute shader reads them through a heap view: it now gets them, and was
refused the view before.

What a wrap costs: it shows the title's own physical pages, so it adds no memory to the process
and takes no process address space (Metal gives it a GPU address range of its size). Measured on a
174 MiB view of title pages mapped in descending pool order (a local test): the process footprint
(`phys_footprint`) stayed at 241 MiB through the wrap and two dispatches that read through it.
Metal's `currentAllocatedSize` counts the wrap once more (+174 MiB), as it counts each pool buffer
over the same pages. In game (M5 Pro, Series S), each large wrap is logged with both numbers
before and after (`a large buffer view wraps the title's own pages`, views from 16 MiB, first 32):
the 174 MiB view (entry 17) at +4 s, footprint 769,473,040 bytes before and after, Metal's count
+182,452,224; the 50 MiB view (entry 9936) at +29 s, footprint 4,156,533,456 before and after,
Metal's count +52,428,800.

What a wrap reads once the title changes its pages: the no-copy wrap keeps the physical pages it
was made over. After the title maps other pool pages at those addresses, or unmaps them, the GPU
still reads and writes the old pages through it, with no fault and no zeros (M5 Pro, macOS 27).
So the host follows the title's pages (`NativeHost::follow_title_pages`): at each submission, if the
pool table changed since it last looked (one comparison otherwise), every heap entry that shows a
wrap, or that was left null for a gap, is mirrored again when the signature of the mappings under
it has changed (`NativeHeap::title_views` keeps each one's range and signature). A remapped range
gets a new wrap, a range with a page unmapped becomes the null view, and a gap the title maps later
is wrapped then (logged: `a heap buffer view's title pages changed: mirrored again`, the first 64
of views from 16 MiB and of smaller ones each). An entry the title has since filled with another
record (plain stores) is dropped from the list. It
matters for entries a shader loads from the heap itself, which no bound table brings back to
`remirror_tables` (the cullers' entry 17), and for an entry the title writes once while it keeps
mapping pages into the range (Ketan-Kapse's fork saw that, #258). Here the title does not remap
entry 17: in a 300 s world run its signature was the same at the 1st, 10th, 100th and 1,000th look
(`following the title's pages under heap buffer views`, logged at those looks with the views from
16 MiB; pool-table generation 6,742 to 321,276), and each of the three large views was wrapped once.
The pool table changed about 2,600 times a second in that run, so a look runs at most once per
submission. The title copies one view into many entries (54 copies of the 174 MiB view, 12 of the 50
MiB one at the 1,000th look), so a look walks the pool table once for each distinct range, not
once an entry: a look like that one took 2.7-3.1 ms with the pool table locked, and 60-90 us now
(about 12 looks a second in that run; measured by `memory::signature_timing`, an ignored test run
by hand). Tests: `tests::copies_of_a_wrapped_view_are_followed_with_one_walk`;
`tests::a_wrapped_view_follows_title_pages_remapped_or_unmapped_under_it` maps a view's second
page to another pool page, then unmaps it: the view reads the new page, then zeros. Without the
step it read the old page both times. Limits: work submitted before the change still reads the old
pages; a range partly unmapped reads zeros as a whole, where a reserved resource reads zeros only
at its unmapped tiles (marked shortcut in `title_alias`).

A view one pool run holds is followed the same way (2026-11-28). Its heap entry points into the
pool's buffer at the pages the title had under the view when the entry was written. The title frees
memory and takes it again at the same addresses, with other pool pages under them, and writes the
same record for its view (a view of memory without a resource object is its address and
description, nothing else), so `remirror_tables` left the entry alone and `mirror` had dropped it
from `title_views`: shaders read whatever the old pages held by then, and wrote into it. Measured in
300 s world runs with the Series S profile: 2,048 such views moved in their pool under the same
title address in one run (112-byte views at heap entries 28,000 to 36,000, about 1,000 of them at
once); in another, a check of the bound tables' entries at each draw and dispatch found the host
entry pointing away from its view's memory more than 1,000 times (a 1,872-byte view whose memory
had gone from one pool address to another, for one), and 3 times with the views followed (an
unordered view of 793,296 bytes whose own address had changed under the same record: not this, and
not explained). Buffers that held foreign data were how it showed: the records of indirect
dispatches read as millions of groups (`ExecuteIndirect on the native host`). Following the views
does not stop those records: headless, none was past the limits in three runs with the views
followed (0 to 43 a run in seven without), but a windowed run of the same build had 15. Cost: the title's tables
advance through its heap and the entries behind them stay followed, 572,863 views after 300 s, and
a look walks the pool table once for each distinct range: 4.7 ms a look on average over 1,000
looks (1.6 % of the run; frames in 300 s 2,331 and 2,441, against 2,304 to 2,368 before).
shortcut: every followed view's range is walked at each look; keep the title ranges the pool table
changed since the last look and walk only the views over those if the looks get slow.
On this branch the quick mirror of a plain buffer view follows such a view too: it takes the
signature kept with the pool mapping it resolved (one walk a mapping and pool-table generation,
`NativeHost::resolve_pool_followed`), which is the view's own where its 16 KiB pages are all in
that mapping. A view shown through a span is followed by `refresh_spans`, not here.
`VICTORY_FOLLOW_POOL_VIEWS=0` turns the following off. Test (CPU):
`mirror_tests::a_pool_run_view_is_followed_by_the_quick_and_the_general_mirror_alike`.
Test: `tests::a_view_one_pool_run_holds_follows_title_pages_remapped_under_it` (a read through a
view whose page the title mapped from another pool page, then a store: it went to the old pool page
before).

In game, the G-buffer's mesh records stayed zero after the GPU ran the frame with this change
alone, as read from the CPU (a read the reset pass makes meaningless, #258). With #253 and the
view-stride table (#264) as well, the G-buffer's targets are 11 to 15 % covered in a warm world
run, against 0 to 8 % before.

## View addresses on the native host (#306)

A shader that reads a buffer view's title address from its descriptor (dwords 0-1, the start of a
BVH walk), or a texture view's size fields, gets them from the view addresses, the translator's
root SRV `t1` of the memory space (`victory_shader::emit`, "View addresses"; `HostShader::
view_addresses`). The native host bound no such table and refused every such program ("needs view
addresses or write marks"; write marks stay refused, as "needs write marks"). Each resource heap now
has one (`NativeHost::view_addresses`, `NativeHeap::addresses`): four dwords per title entry, a
buffer view's title address (dword 0, and the low 16 bits of dword 1), a texture view's size fields
(`descriptor::texture_words`, the D3D12 path's, now shared), zeros for anything else. It is made
the first time a shader reads it, from the heap's records as they are then, and kept current by
every mirrored write (`NativeHost::mirror`). It follows the page table in the argument buffer
(`Binding::view_addresses`). Cost: 16 bytes an entry of each resource heap a shader reads it
through (16 MiB for 2^20 entries), made only for those heaps. shortcut: an entry the title copies
as bytes outside a bound table keeps its old words until it is mirrored, as for the view-stride
table. Measured offline (27 November): the 7 compute programs of the boot-dumped corpus that #304
lets translate but the host refused for view addresses now make their Metal pipelines (not run;
six walk title memory from a view's address, one reads the heap only). In the all-shaders boot set
(4,921 containers) 44 translated programs read the table: 42 compute, 2 pixel, no vertex. Test:
`heap_tests::a_compute_shader_reads_title_memory_at_a_heap_views_address` (a raw SRV's address read
from its descriptor, the word there stored to the output; refused before, and with only the
refusal lifted the converter refused the pipeline: "Resource SRV in space 2 register 1 ... is not
referenced by the root signature").

A shader can need both per-heap tables: the view-stride table (#264) and the view addresses. The
argument buffer then holds, in order:
1. the user-data block;
2. the root views, the stride table among them (root SRV 255 of the root-view space);
3. the page table (`t0` of the memory space);
4. the view addresses (`t1`).

`Binding::layout` gives the converter that order, and `NativeHost::translated_args`,
`memory_args` and `view_address_args` fill the buffer in that same order. Test:
`heap_tests::a_compute_shader_reads_both_the_view_strides_and_the_view_addresses`. Its compute
program stores through a buffer it takes from the heap itself, and loads the word at an SRV's
title address. Swapping the two memory-space tables, in the layout or in the fill, makes it read
a decoy view's word instead.

The table gives every field it doesn't hold as 0. The translator refuses a program that can see a
bit of one of them, rather than let it read 0 (`Lower::view_addresses`, `Lower::seen_bits`).
Refused fields:
- a buffer's stride and swizzle (dword 1 bits 16-31) and its dwords 2-3;
- an image's base address, minimum level and format (dword 0, dword 1 bits 0-29);
- an image's dword 2 bits 30-31, its tiling (dword 3 bits 20-27) and its dwords 4-7.

The message is "a view address field the table gives as 0: " and the field.

The bits a program can see are followed through its readers:
- `s_and_b32` intersects the observable result with its constant mask, including a mask
  held in an SGPR by up to four `s_mov_b32` definitions;
- `s_pack_ll_b32_b16` keeps the low half;
- scalar moves, bitwise AND/OR, 32-bit logical shifts and unsigned bit-field extraction
  propagate the result's observed bits back to the source, four readers deep;
- a live SCC zero test observes all surviving result bits, even if later data masks discard
  them; 64-bit right shifts of the high dword retain the existing SCC-unread restriction;
- any other reader, or a phi, conservatively sees every bit.

This includes size queries written as shifts and extractions, without treating the discarded
address/format bits as reads. It does not authorize any additional table fields.

Measured offline (27 November, the 4,921-container all-shaders boot set, main 465db23b + #304):
- 44 translated programs read the table: 42 compute, 2 pixel, no vertex.
- 40 of them read a buffer's dword 1. 23 keep its low 16 bits with `s_and_b32`, 12 pack them with
  `s_pack_ll_b32_b16`, and 5 shift the address pair right with `s_lshr_b64` before masking.
- None reads an image's dwords through the table.
- With the check, all 44 still translate:
  - 40 have the same output;
  - 3 no longer load a dword whose readers are never lowered;
  - 1 is changed only in its refusal message.
- 11 programs that were already refused now name the field (10 a buffer's stride or swizzle, 1 its
  record count or format).

Test: `gfx_refusal_tests::view_address_fields_the_table_gives_as_0_are_refused`. It runs one
refusal per field class, plus accepted reads of a buffer's address (whole dword 0, dword 1 masked
to 16 bits, or shifted with `s_lshr_b64` and masked) and of an image's size fields. Without the
check, a read of a buffer's whole dword 1 translated.

shortcut: the kind of view is the load's (eight dwords at a whole descriptor are an image), and the
swizzle reads as the identity.


**The resource heap's own memory read as data.** Two compute programs of the prologue
(`121f3539604bca56`, `2bffc47bf9036ce6`) read a heap entry's dword 2 per lane with
`global_load_dword` at the heap address (its ResourceHeap user SGPR) plus the lane's index times 32
plus 8, and test `(records & ~15) == 0` for a null entry before a waterfall over the same entries.
The title's heap memory holds the host's records there (tag, index, generation), not console
descriptors, so it was refused (as "a root UAV or typed root view", the global load's address being
built on the heap's root). Since #545 the view addresses hold eight dwords an entry, at the same
32-byte step as the console heap, so `Lower::flat` reads such a load from them at the same offset.
For a buffer the host now also writes dword 2, the record count (0 for an entry with no address, so
it still reads as null). shortcut: the count is the view's size in bytes; the console counts the
elements of a strided view, so it is right for a raw view and for a null test, and a guess for any
other use of it. Test: `native_tests::a_global_load_of_a_heap_entrys_dword_reads_the_view_addresses`
(refused before); the mirror tests check dword 2 of a buffer entry.
## Descriptor dwords read as data

The console compiler computes sizes from descriptor bits instead of querying them; those fields
are rebuilt from the host view (`Lower::descriptor_data`). A dword read as *data* is different: a
view's address is what the host's view addresses hold, dword 0 (and, for a buffer, its high half
in dword 1 bits 0-15 under the binding's stride, see "View addresses on the native host"), and
both are served. The dwords with no host value are refused as "a descriptor's address or format
read as data", followed by a colon and the dword: "a buffer's dword 3 (format and type)" or "a
dword outside the descriptor" (dwords 1-3 of an image come from its size fields there). Nothing
else is lowered: the native Metal host serves view addresses but no formats, and would have to
first.
`pipeline::pieces_tests::the_host_refuses_a_descriptor_dword_read_as_data_naming_it`
(`victory-gpu`) checks the refusal on the native host's own path: the container made from the
title's pieces, the host's options. The story-load log of issue #110 (Series S) has three
compute programs refused with the old message.

## Ray-tracing structure builder defaults off

The native host suppresses the title's BVH builder unless `VICTORY_BVH_BUILDER=1`.
The value must be exactly `1`; unset, empty, `0`, and other values leave it off.
The policy is read once per process, shared by dispatch recording and translation.
It logs once: `ray-tracing structure builder off (VICTORY_BVH_BUILDER=1 runs it)`.

The detector ports the 7900XTX fork's `spill::is_spilled` rule: a compute program
has at least two hardware user SGPRs, and the first nonempty root parameter past
those registers starts at user-data index 16. This is a title-specific identification
of the structure builder, not a general test for ray-tracing shaders. Both DXIL/XDAT
containers and native ACCC/FSPX pieces go through the existing native-program parser.
The shader is classified on registration, before prewarm workers can translate it
and release its container; each single-compute-stage pipeline retains the flag.

`Dispatch`, `DispatchX`, and single-command indirect compute dispatches (types 2 and
105, with or without a count buffer) return before host pipeline creation or native
command recording when their builder pipeline is off. The periodic `native draws
so far` line adds `bvh_builder_skipped`: one per direct request, or the maximum
record count for an indirect request. This is a count of suppressed requests, not
GPU-executed work; the CPU does not read the indirect count buffer.

While off, native translation sets `Options::bvh_no_hit`. Both BVH node-test
instructions emit the console miss encoding without forming or reading a node
address: `(+infinity, 1.0, 0, 0)` for triangle types and four `0xffffffff` children
for other types. The option is included in the existing shader-cache settings key,
so opting in cannot reuse a no-hit translation and opting out cannot reuse node
reads. Generic/D3D12 translation keeps its existing full-intersection default.

This mitigates the reported empty-AABB overwrite of title memory by preventing
builder stores; the suspected relationship to the native pointer crash remains
unverified without a game run. `VICTORY_BVH_BUILDER=1` restores the existing native
builder/intersection path and its per-pipeline translation/conversion refusals.
It does not port the Wine fork's separate whole-builder readiness/rest scheduler
or establish that all builder stages can run safely on Metal.

CPU regressions cover the detector's boundary cases, native pipeline tagging after
prewarm releases the source, exact opt-in parsing, and both node-test instructions
for all eight node types with and without no-hit lowering. The switch/translation
agreement test runs in separate processes with the environment unset and set to `1`.
No GPU or game was run for this change.


#### November 26 story-load corruption investigation (offline)

The n2/n3/n4 crashes are reads through corrupted pointer fields, with several
workers failing together. The n4 fault obtains its pointer from an object field
before attempting a vector byte read; the pointer contains plausible float
words. This identifies the damaged field, not its writer. The logs do not map
shader UAVs or DirectStorage page destinations to that field. No game or GPU
execution was available for this investigation; crash resolution remains unverified.

Two independently reproducible native memory bugs were fixed. Descriptor mirror
receipts now include mapping and resource generations, and only successful mirrors
are cached. Otherwise a UAV whose title record did not change could keep writing
its previous physical pool slice after a remap. Page-table memory now belongs to
the backend buffer, rather than a host allocation freed after eight replacements.
Metal command buffers explicitly name these host buffers even when pool residency
sets are enabled, retaining their allocations through completion. The CPU-only
`native::host::mirror_tests` cover remap/retry and more than eight table replacements.
Title pool mappings still use shared, no-copy Metal storage; no speculative flush
or extra CPU/GPU memory copy was added.

The reported constant-mask increase predates the console-flow changes: n3 already
contains these refusals after mesh dispatch began reaching pipeline translation.
The sampled programs have mesh allocation, barriers and LDS, while the native
piece path guesses their stage as VS. Arbitrary mesh lane partitions remain
refused until stage/register and mesh-output information is decoded. Enabling
those masks in an ordinary vertex shader would hide the missing stage contract.

Shader resource tracking now folds both words of constant `s_bfm_b64` sampler
construction and cancels identical SSA terms in XOR-encoded descriptor spills.
Real descriptor edits and runtime-built samplers remain refused. Graphics lowering
can read any lane of a proven whole-wave reduction after EXEC restoration because
the result is uniform; partial reductions remain refused. Synthetic GFX10 tests
cover each boundary. The reference translator was compared, but its existing wave
simulator does not itself solve the post-restore readlane case.

`cargo run --release -p victory --example native_pack -- /outside/repo/shaders.rpf`
reconstructs the native guessed graphics containers, with optional comma-separated
container hashes as the second argument. It only translates on the CPU and prints
identities/outcomes. The November 26 corpus went from 3,873 to 4,273 translated
pieces out of 18,837; all previous successes still translated. Of the 475 n4
graphics refusal records, 127 pairs now translate both stages independently.
This is not proof that Metal accepts the linked pipeline or that its rendering is
correct. The separate 25,889 archived-container scan was unchanged at 25,619
successes. Runtime compute-piece containers have different hashes and root blobs;
those archive counts must not be used to claim their runtime refusals disappeared.

Next live evidence needs the writer of the corrupt object field: correlate GPU
UAV/page-table pool offsets and DirectStorage destination pages at completion.
The n4 tail also contains a 2.2-second held queue wait and a Metal texture row-pitch
assertion. Neither is proof of which writer damaged the field. Detailed log times,
reason counts and limitations are recorded in the external investigation report.
Most pixel programs refused with these reasons (and with "a descriptor read only as data") read no
descriptor word at all (27 November, offline corpus). The console compiler reuses a register that
last held a descriptor dword (often a sampler's, loaded from the sampler heap) for a constant it
loads in an `if`; at the join after it, the skip edge brings the stale dword together with a flag
mask set to 0 (`s_mov_b64 s, 0`), and the code that reads the register sits behind
`s_and_b64 vcc, cond, flag; s_and_b64 s, vcc, exec; s_cbranch_scc0`, which those lanes never
enter. `Lower::dead_on_edge` could not show that: a branch on a joined mask (`Atom::Phi`) known 0
or every lane on the path now goes one way (`Lower::joined_mask`), `konst` knows `s_mov_b64` of
an integer inline constant and `s_and` with a zero dword (and its SCC), a `v_cmp_*` into SGPRs
passes the stale value on as scalar arithmetic does, and a result the path fixes (an AND with 0)
holds nothing of it. Corpus: 651 programs gained (493 pixel, 158 vertex), 0 lost, 0 changed; of
the world run's 14,508 pixel draws dropped for these two reasons, 12,156 were of pipelines whose
every stage now translates. Tests (`victory-gpu`, Metal): `stale_tests`. Still refused, rightly
for now (null tests of dword 1 were fixed later, "Null tests of image dword 1"): buffer dwords 2-3 and image dwords 5-7, which no host table holds.
for now: buffer dwords 2-3 and image dwords 5-7, which no host table holds.
for now: buffer dwords 2-3, which no host table holds.

**An image's tail dwords (5-7).** A program that both samples a descriptor and reads later dwords
of it as data (`s_load_dwordx8` at a whole descriptor, which the console compiler also re-loads to
size from) names the console's field, and one that stops there used to be refused. The fields are
the console's `SQ_IMG_RSRC_WORD5-7`: a writable view's array pitch 1 with 0 otherwise (bits 0-3,
which tells a bound volume from a whole one), the last level (MAX_MIP, the level count less one,
bits 4-7) and the tuning value 4 (PERF_MOD, bits 20-22); dwords 6 and 7 hold the compression
block sizes and metadata address, 0 for a view without compression. A null descriptor gives 0
for all three. Reading the family's eleven programs (offline, 28 November): every one masks dword
5 with 15 and compares the array pitch to 1, to choose between a bound volume's depth and a layer
count, as the drivers do; dwords 6 and 7 are compared, never used to place anything, and their
compression fields are 0, which says no compression. shortcut: MIN_LOD_WARN (word 5 bits 8-19) and
the MSAA word 5 (MAX_MIP is log2 of the sample count there) read 0. Tests:
`gfx_refusal_tests::an_image_descriptors_tail_dwords_read_as_data_translate` (translation) and
`memory_tests::a_view_descriptors_tail_dwords_are_the_arrays_fields` (the values, SRV, writable
view and null entry, on hardware and WARP).

A texture size query uses the four-dword shape, though, and dword 1 against 0 is what guards it:
the console's dword 1 is never 0 for a view and only for a null descriptor. The table's dword 1 is
a host encoding, guessed since nothing documents those bits: bit 0 (which an image's word leaves
free, its address being above it) says the entry holds a texture, bits 1-15 its address's high
half, and bits 30-31 the low two bits of its width less one, which the size queries read out of
dword 1. `Lower::image_size_half` takes a four-dword load at an index scaled to whole descriptors
(`s_lshl_b32`, 5) when every reader keeps only a size field (a constant `s_and_b32` or
`s_bfe_u32` within width, height, first and last level) or tests dword 1 against 0;
`view_addresses` sets bit 0 when the entry's dword 3 (an image's `0xFAC` and levels) is nonzero.
The table gives a buffer's dwords 2 and 3 as 0, so the image reading of a buffer entry would size
it 0: the bit says "a texture" and a buffer reads as a null entry, taking the program's null
branch rather than a wrong size. Any other reader keeps the buffer reading of the four dwords and
its refusals. The 723 programs of the corpus refused with "a view address field the table gives
as 0: a buffer's stride or swizzle" are of this shape. Tests:
`gfx_refusal_tests::a_size_query_of_a_view_at_a_descriptor_index_reads_the_table`
and, on the host, `memory_tests::a_size_query_of_a_view_at_an_index_reads_its_size_fields`.

The table entry is 32 bytes, as a heap record is, and holds eight dwords; both kinds' dword 0 is
the view's address in title memory (the pointer the host itself uses: a buffer's or texture's
data, as a buffer view's dword 0 always was). A buffer's dword 1 holds its address's high half in
bits 0-15, and a four-dword load has the binding's stride put above it by the translator (bits
16-29), which is a property of the draw, not of the record; an eight-dword load refuses the high
half, the table putting 0 there. A null entry and anything not a heap view read all eight as 0.
Tests: `gfx_refusal_tests::descriptor_dwords_read_as_data_say_which` and, on the host,
`memory_tests::buffer_descriptor_address_words_read_as_data`.

**Null tests of image dword 1.** Before it sizes an image from its descriptor the console
compiler tests dword 1 against 0 (`s_cmp_eq_i32 d1, 0; s_cselect_b32 size, 0, size`): a null
descriptor is all zeros, and a view's dword 1 is never 0, since its format field (bits 20-28) is
nonzero for every image format (RDNA2 `IMG_FORMAT` 0 is invalid). The rebuilt dword 1 of
`Lower::descriptor_data` held only the width bits (30-31, width - 1), so a view of width 4k + 1
read as null and was sized 0, and a null view (host size 0) read as one of width 65,536. When the
code tests the dword against 0 and otherwise reads only its width bits (`s_bfe_u32` or
`s_lshr_b32` from bit 30) or passes it to an image instruction as the descriptor, and no join
takes it (`Lower::width_bits_or_null_test`), dword 1 is now 0 for a view of size 0 and has
format bit 20 set otherwise: exact for such code, which sees no other bit. Anything else that
reads it keeps the old dword. The view-address table path (`view_addresses`, a whole image
loaded only to read its size fields) does the same from the table's four dwords: dword 1 is 0
when the entry's dword 3 is 0 and has bit 20 set otherwise. The host writes dword 3 of every
texture entry with the identity swizzle (`descriptor::image_words`, 0xFAC), and a null, never
written or buffer entry as 0. Test (`victory-gpu`, Metal):
`heap_tests::a_null_test_of_view_addresses_tells_a_view_from_an_empty_entry` (a 5x8 placed view
read as null before; corpus: 0 outputs changed, no program reaches it today). Test (`victory-gpu`,
Metal): `heap_tests::an_image_whose_width_bits_in_dword_1_are_0_is_no_null_descriptor` (a 5x8 image
read as null before). Corpus (tmi-agent, 21,600): 0 newly translated, 0 regressed, 2,739 outputs
changed (94 compute, 589 pixel, 2,056 vertex), each a program whose rebuilt dword 1 is tested
against 0.

**A size-only waterfall loop over a shifted heap index.** Many world compute programs (light and
volume passes) size a 1D image in one waterfall loop and read it in a second: each loop reads the
first lane's heap index (`v_readfirstlane_b32`), shifts it left by 5 to the byte offset of whole
descriptors (`s_lshl_b32 s, s, 5`) and loads the descriptor at that offset, the sizing loop only
its first four dwords. A load read only as data takes its view kind from another load of the
same descriptor; the two were the same only when the offset was the first-lane read itself, so
the sizing load fell to the view-address table, which holds no dword 2 or 3 for a four-dword
load, and the program was refused ("a descriptor read only as data", 705 compute programs). Two
offsets are now the same also when each is the first-lane read of one VGPR value shifted left by
one constant: every lane of both loops then names the same heap entry. Test:
`lower::tests::a_waterfall_loop_that_sizes_by_a_shifted_index_takes_the_kind_of_the_sampled_one`.
Corpus against the null-test commit: 358 newly translated (355 compute, 3 pixel), 0 regressed, 6
compute outputs changed (sizes now from the view itself, not the view-address table), 350 refused
for another reason (153 "a lane-mask join of an untracked mask: data, at a join of several
edges", 93 "a lane mask holding lanes elsewhere read as data: a program input", 74 "an image's
dwords N to N", 28 "a value the translation could not make", 2 others). Of the windowed world
run's 677 dropped compute dispatches a frame (20261127-235056), the 85 programs now translated
made 181.

**What the host reports as a null image's size.** A texture entry of a resource heap that no
view was written to is the zeroed entry the backend made the heap with (`create_heap`), as is
one whose texture was released or evicted (`clear_entry`); a size query of it reads 0 by 0 on
Metal, which is what the null test above takes for a null view. A view of no resource
(`create_srv` with a null resource, D3D12's null descriptor) used to leave the entry as it was,
so a size query read the size of the texture shown there before; `NativeHost::mirror` now clears
the entry for it. Test (Metal): `heap_tests::a_texture_entry_never_written_or_null_has_size_0`
(0 by 0 never written, 5 by 8 for a view, 0 by 0 again after a null view; the last refused to
mirror before). Still not 0: a record the title zeroes with plain stores keeps its old entry
(as for buffers, see the stride table), so a size query there reads the old view's size.

**Descriptors spilled on several paths.** The console compiler spills descriptor dwords to lanes
of a VGPR (`v_writelane_b32`) and reads them back (`v_readlane_b32`) after joins where the arms
spilled different descriptors to the same lanes (a register allocator's spill slots: one VGPR
holds hundreds). `restored` takes a read-back only when every edge brings one SGPR value, so
these were "a descriptor neither loaded nor built" (305 compute programs, 111 of the world's,
210 dispatches a frame). `Tracer::phi` now takes a read-back whose VGPR, past writes to other
lanes, is a phi (`spill_phi`) as a phi of that block too: on each edge the dword is the SGPR
written to that lane on the edge's path (`slot`; a further join must agree on it, else "a
spilled descriptor joined twice"), and the descriptor is classified per edge as for SGPR phis,
which lowering then joins as a heap index at the join. Not a guess: `v_writelane_b32` writes the
lane whatever EXEC is and `v_readlane_b32` reads it, so the dword read back is the SGPR the path
taken spilled there, as for SGPR joins. Tests:
`lower::tests::a_descriptor_spilled_on_two_paths_is_the_one_of_the_path_taken` (refused without
the rule) and `a_descriptor_spilled_on_only_one_path_stays_refused`. Corpus against the
shifted-index commit: 4 vertex programs newly translated, 0 regressed, 0 outputs changed, and
the 305 compute programs now stop later: 123 "an image's dwords N to N", 114 "a lane mask
holding lanes elsewhere read as data: a program input", 65 "a buffer's dword 1", 3 "a register
joining a lane mask and data".

**Spilled dwords the host has no value for.** World compute programs that size an image from its
descriptor (so `Lower::descriptor_data` rebuilds dwords 1-4) also spill the whole descriptor to
VGPR lanes and reload it before the image instruction. Dwords 5-7 (and a buffer's address) have
no host value, so the `v_writelane_b32` of them failed and took the whole spill VGPR, read for
its other lanes, with it: refused as "an image's dwords 5 to 7". The lane now keeps its old value
when nothing reads it but `v_readlane_b32` that the structure pass restores to the spilled SGPR
(`Lower::spill_of_missing`: through joins and writes of other lanes; any other read of the VGPR,
a per-lane copy say, keeps the refusal), and such a reload is that SGPR, still with no value, so
reading it as data stays refused and only the image instruction (whose descriptor the host binds)
uses it. Tests: `lower::tests::a_descriptor_dword_with_no_host_value_spilled_and_restored_is_no_data_read`
(refused without the rule) and `a_descriptor_dword_with_no_host_value_spilled_and_read_per_lane_stays_refused`.

## Ambient stand-in for the screen probes' light

With the builder off the title's rays find nothing, and its program that resolves the diffuse light of its screen probes (`CS_ScreenProbes_TemporalResolve_*`, MetalVI's find) leaves no light and, in blocks of tiles, what the probes' memory held: characters and interiors dark and blotched in squares (the prison yard captures of 29 November). `native::ambient` writes a constant light into the image that program wrote, right after each of its dispatches, direct or indirect: root parameter 1, dword 176 of its table (entry 22), an R32_UINT texture holding R9G9B9E5. The native host's containers carry no program names (none of the 21,617 kept has the name; MetalVI finds it by name on the Wine path), so the image says which dispatches to follow: the unordered view at that place names a 2D R32_UINT texture the title also views as R9G9B9E5 (the alias `Title::shared` makes; at 1080p two 640x360 textures, the resolve's output and its history, and a 2048x512 one). The light is a copy into the view's level and slice, ordered after the dispatch, from memory of the host's own filled with the packed value and registered as an own buffer (16 KiB aligned at both ends, one per size): no kernel of ours.

`VICTORY_AMBIENT=constant:<level>` turns it on, `(1, 0.98, 0.94) * level` packed as upstream's `ambient.rs` packs it (MetalVI's level is 0.3). It is OFF by default since the first run in the game (integ 46e2eadc, 720p, the prison yard at 450 s, `captures/valid-ambient-1159/`): the image test matched at least ten compute programs (`dd22627000d6b3fe` 1280x320, `972b0ae237b3b7c1` 768x192, `dce7cf3f3e5fe032`, `546300fd7f197dfe` and `3e2dcda91a503b1d` 853x480, `1941232da0b1ea74` a pyramid from 214x120 to 14x8, `985efea93a950e24` 320x180, `4e013cd1b466923e` 1024x1024, `4cce0a378dc4a71b` 426x240, `816f5a360245eb94` 128x128): the engine keeps much of its light in R9G9B9E5, and the constant over all of it washed the whole scene out (0.2 % of the pixels dark instead of 23-34 %, the character flat and pale). `VICTORY_AMBIENT_SHADERS=<hash>,...` (16-digit compute shader hashes) limits it to those programs, to find the resolve's one at a time. It steps aside while the builder runs (`VICTORY_BVH_BUILDER=1`). The log says `ambient stand-in for the screen probes' light` once, and `ambient stand-in written after a dispatch (first for this texture)` with the shader and the texture, for the first 16. Tests: `native::ambient::tests::*` (the switch, the packing), `native::tests::texture_tests::the_ambient_stand_in_fills_the_probes_resolve_image` (every texel of the view's level holds the constant once the list has run).

## The device's own memory ceiling, logged at native host startup (issue #8)

16 GB Macs still run the title out of GPU memory past the menus (`kIOGPUCommandBufferCallbackErrorOutOfMemory`),
even with `--console series-s` (#12) and per-encoder residency (#76, which cut real usage from
12+ GB to about 9.4 GB on an 18 GB Mac). Nobody has set a real threshold for when that is a problem
on a given Mac, because nobody has the numbers from a run that hits it on current `main` yet.

Rather than guess a threshold (an earlier version of this change tried a 90%-of-recommendation
warning; worked out against this M2 Pro 16 GB's own real numbers it was silent exactly on the
Series S default #12 steers 16 GB Macs to - `Metal` here reports `recommendedMaxWorkingSet: 12,124
MiB`, and Series S's 7,776 MiB budget is 64% of that even before any host overhead, so a fixed
10% margin never fires where it matters), `native::glue::with_title`
(`crates/victory-gpu/src/native/glue.rs`), the one place the native Metal device is made (lazily,
on first GPU use), now always logs `MTLDevice.recommendedMaxWorkingSetSize`
(`Metal::recommended_working_set`, `crates/victory-metal/src/metal.rs`) alongside the console
name and its declared `title_memory` (GPU-optimal plus standard), in the existing "native host:
Metal" line. No switch is needed: it is a log line, not a behaviour change ("dropped work is
logged loudly", above). Every tester's log now carries the numbers needed to work out a real
threshold, or to see the host's own overhead (texture copies, heaps) once compared against a
run's actual peak Metal memory.

Tests: `victory_metal::metal::tests::recommended_working_set_is_nonzero_on_real_hardware` (the
real device on whatever Mac runs the test suite; on this M2 Pro it reported 12,124 MiB).

## Reverb and convolution DSP (`chad.dll`), a CPU fallback (`VICTORY_GUESS_DSP=1`)

The title's audio DSP coprocessor convolves blocks of float samples with an impulse response
(`crates/victory-hle/src/modules/dsp.rs`). `XDspActivate`'s `StreamDesc::ir` holds that response,
but in the hardware's own partitioned frequency-domain layout, which is not documented anywhere
we have found, so it is not read. Issue #17: outputs were always zeroed, so reverb and
convolution effects played back silent (dry sound, which does not go through this path, was
unaffected).

Guess, marked in code (`synthetic_ir`, `convolve_merged`), off by default behind
`VICTORY_GUESS_DSP=1` since it is unverified against a real run (without the variable, behaviour
is unchanged: silence, as before): a convolution stream (`StreamDesc::kind == CONVOLUTION`) gets a
fixed, deterministic ~100 ms (4,800 tap at 48 kHz) synthetic decaying-noise impulse, unrelated to
the title's own response, convolved with the input per channel and scaled by the command's
`gains`. `gains` is itself a second guess: it is read as one gain per output channel, as likely to
actually be `[dry, wet]`, in which case a mono stream's second element is never read.

The tail is carried across blocks (`Stream::history`, the last `ir.len() - 1` frames of input,
fed back in as the start of the next block) rather than reset at every boundary, so a continuous
input does not click at the block rate. This is still a CPU-fallback coloration, not the title's
actual reverb: a real room's decay is 300 ms or more, well past what a per-sample scalar
convolution can do without an FFT-based engine. `Stream::scratch` is reused every call instead of
allocating, and the title's input is always copied into it before any write to the output buffer,
in case the two happen to alias.

`VICTORY_TRACE_DSP=1` logs the leading floats of a convolution stream's own `StreamDesc::ir` at
activation (`trace_ir`). It exists to let a future run with the real game settle what format that
data is actually in (time-domain samples, in which case `ir_floats` for a given `ir_seconds` would
land near `ir_seconds * 48000`, or something else) and replace this guess with the real thing.

`VICTORY_DUMP_DSP=<dir>` goes further: at activation it writes a convolution stream's whole own
`StreamDesc::ir` to `<dir>/stream<n>_ir.f32` (the title's bytes, not the synthetic tail; capped at
16 Mi floats, logged as truncated if longer), and each `XDspSubmitCommand` appends the command's
gains and input block to `<dir>/stream<n>_blocks.f32` and the block the stream wrote - silence, or
the `VICTORY_GUESS_DSP` result - to `<dir>/stream<n>_out.f32`. A run with both set captures what
the title sends and hears, to validate the guess against the real effect once the hardware's
partitioned IR layout is known.

Tests (`modules::dsp::tests`): `convolve_merged_is_a_causal_fir_per_channel_scaled_by_gain` and
`convolve_merged_reads_history_as_the_frames_before_the_block` (the convolution math against
hand-computed values), `a_block_split_matches_one_convolution_over_the_whole_signal` (splitting one
signal into two blocks and carrying history gives the same result as convolving it in one go - the
property that stops the tail from clicking at block boundaries), and
`convolution_stream_as_the_title_drives_it` (the exported `XDspSubmitCommand` path, with
`VICTORY_GUESS_DSP` set, no longer returns digital silence for a convolution stream with real
input), and `dump_captures_the_titles_ir_blocks_and_output` (`VICTORY_DUMP_DSP` writes the title's
own IR, and every command's gains, input and output blocks, in order).

## Depth-stencil textures are not watched or uploaded from CPU memory

Depth and depth-stencil textures (`Format::D32Float`, `Format::D32FloatS8`, `Format::D16Unorm`,
including placed or typeless depth resources such as DXGI formats `19`/`20`/`45` and `118..=120`)
are GPU targets whose CPU tile layout in `resource::native_info` describes plane 0 alone (4 or
2 bytes per texel), whereas Metal backs combined depth-stencil formats as `MTLPixelFormat(260)`
(`Depth32Float_Stencil8`, 8 bytes per texel). Watching or uploading CPU memory for those textures
previously caused `victory_metal::gfx: upload_texture skipped: D32FloatS8` warnings in
`transfer_fits` (`row_pitch` smaller than Metal's combined depth-stencil row bytes) and wasted
CPU hashing/detiling work. `Title::realize` and `Title::sync_keys` now exclude `desc.format.is_depth()`
from `watch`, `VICTORY_MAGENTA`, `unloaded`, and CPU detile/upload (test: `victory-gpu`
`native::texture_tests::depth_textures_are_not_watched_or_uploaded_from_cpu_memory`).

## Depth textures compute writes: colour twins (#258)

The tiled light draws test equal against a 1280x720 depth target of DXGI format 118, the console's `D16_UNORM_S8_UINT` (119 and 120 are its `R16_UNORM_X8` and `X16_G8_UINT` reads; the host keeps it as 32-bit float depth with stencil). Compute programs write that material depth through unordered views: `R16_UNORM` views of its depth plane and `R8_UINT` views of its stencil plane (`VICTORY_TRACE_TARGETS=1` lists it among the UAVs of `f0c91b4d2578f5bf`, 160x90 groups, `570f1473f4641b30` and `bad01f53f53248e5`). A colour view of a depth texture is the depth texture itself (`create_texture_view` keeps its own format), so compute wrote the depth texture directly. Metal does not support shader writes to a depth texture, and on an M4 Pro the result is this: a blit copy of the depth plane reads what compute wrote, but a later render pass's depth test does not see it. A full-screen draw tested `LessEqual` against compute-written depths failed at every pixel, where it should have passed at 10 of 16 columns (the test below, run on main).

Now a depth texture gets a colour twin (`TexDim::D2` or `TexDim::D2Array`, with all of its host mip levels and array slices) at the first unordered view of its depth plane, whether object or placed (`NativeHost::depth_twin`; `VICTORY_DEPTH_TWINS=0` turns it off): `R16Unorm` for a 16-bit depth texture (the shadow maps, DXGI 53 as a depth target), `R32Float` for a 32-bit one. An `R16_UNORM` view of a 32-bit depth plane writes the twin as 32-bit floats, and depth-plane shader views (including DXGI 21 `R32_FLOAT_X8X24_TYPELESS`, console 119 `R16_UNORM_X8_TYPELESS` mapped to 21, and DXGI 46 `R24_UNORM_X8_TYPELESS`) read the twin too; entries mirrored before the twin existed (including bindless entries outside `Root::Table` spans and placed-view aliases sharing the same host texture) are re-mirrored onto the twin immediately. The newer contents (`Depth`, `Twin` or `Both`) move between the two where the use changes (`NativeHost::twin_copies`), as VIctory's `twin.rs` does on the D3D12 path: into the twin before a compute pass (`Twin`) or a render pass that may sample it (`Both`), and into the depth texture before a render pass whose depth target it is (`Depth`) or a copy to or from it (`Depth` when written, `Both` when only read). Each copy transfers every `(slice, mip)` subresource once per change through the twin's staging buffer (`DepthFromDepthStencil`). A depth clear makes the depth texture the newer side without a copy; a stencil-only clear leaves the depth plane's side unchanged.

Guesses:
* The title writes `k / 65535` through an `R16_UNORM` view of the 32-bit plane, the very float its draws rasterise for that depth. VIctory's D3D12 path converts `k` to `k * 0x37800080`; the host writes the float the shader stores.
* The stencil plane's unordered views (`R8_UINT`) still reach nothing.

Cost: one twin and one buffer of its size for each depth texture compute writes. One world run made 108 twins: the material depth, 3 other depth targets of 1280x720 to 1920x1080, and 104 shadow maps of 512x384 to 1536x1536. Had they all been alive at once, that would be about 97 MB of twins and as much in buffers.

Measured on one Mac (M4 Pro, 48 GB, Series S, warm cache), on a working branch (main of 27 November morning, plus a placed-view alias like the one main has now, and other changes of ours), not on this main:
* Before the twin of the material depth (r162), the prologue's window scene was washed out: in the screen captures from 199 s to 423 s, the mean luminance was 164 to 174 of 255, and no pixel was dark (below 16). With it (r163, r164), the scene was lit at sunset, close to the Wine route's picture of the same scene: a mean of 26 to 29, with 67 to 72% of pixels dark. We did not measure why the scene was washed out without the twin; the light draws then tested against a depth plane compute had not written.
* With twins both ways (r164): 480 s with no GPU error, 1.8 to 1.9 world frames a second.

Tests: `tests::a_draw_tests_against_the_depth_compute_wrote_through_an_unordered_view` (needs the Shader Converter: in one list, a depth clear, a `tex_fill` dispatch that writes x / 255 through an `R32_FLOAT` unordered view of a `D32_FLOAT` texture, then a full-screen draw at depth 0.02 tested `LessEqual`; it passes at columns 6 and up, and on main it passes nowhere), `texture_tests::an_unordered_view_of_a_depth_texture_writes_a_colour_twin`, and `texture_tests::a_depth_twin_and_its_depth_plane_hold_the_same_texels` (DXGI 118 and a 16-bit depth texture: what the twin holds goes into the depth plane and back bit for bit).

## Command buffers of at most N passes

macOS stops a command buffer that runs too long on the GPU (`kIOGPUCommandBufferCallbackErrorTimeout`). With the ray-traced passes running, a world submission of 72 to 80 passes ran 6 to 21 s on an M4 Pro and failed so again and again (13 time-outs in 600 s of one run), although none of its passes alone took more than 1.4 s when each was timed in a command buffer of its own. With `VICTORY_PASSES_PER_BUFFER=<n>`, `submit_passes` (`victory-metal`, `gfx.rs`) commits a submission's passes in command buffers of at most `n` passes. The default is 0, the whole submission in one command buffer as before: the split has only run on that one Mac. 1 is the safest value: with 8, three runs of 490 to 800 s had no time-out, but a later run with more of the world's passes running had one piece of 8 take 6.3 s and time out (11 time-outs in 339 s), while one pass per command buffer had no GPU error in 337 s. A slower GPU, or a heavier pass, may need fewer passes a piece than a faster one; the cost of 1 is more command buffers.

The earlier pieces are committed as they fill: each gets the submission's waits again (values already reached, since the host keeps unsatisfied waits on the CPU) and the heaps' residency sets again (`Metal::next_piece`): a residency set keeps its allocations resident only for the command buffers it is given to. A first version that attached them to the first piece alone faulted the GPU (`kIOGPUCommandBufferCallbackErrorPageFault`) in the world's later passes, the tiled cascade shadows and the final gather, 90 to 135 s into every run; it did not with every submission waited for on the CPU, and two runs of 307 and 339 s with the sets attached per piece had no fault; encoders stay in order across pieces through the order fence where it is in play, and through Metal's tracking otherwise.

What a submission owes if the GPU fails it (`Owed`: its bottom-of-pipe value writes, its fence signals, the queue's order event) is split among its pieces. Each piece owes the value writes of its own passes and ends by raising the submission's piece event to its number; the next piece waits for that value. The last piece owes the fence signals and the order event too. A piece the GPU fails pays its own share on the CPU, once (the writes, then the event), so the next piece still runs, the later pieces' writes and signals come from the GPU, and nothing is paid twice. Each piece is in flight on its own (`recover_lost` pays one Metal never reports on, which also lets the next piece go). Guess: a failed piece does not raise the piece event itself; if Metal did run that signal, the next piece could start before the CPU has written the failed piece's values. Tests: `owed_tests::a_long_submission_is_cut_into_command_buffers_of_at_most_n_passes`, `owed_tests::a_failed_earlier_piece_pays_its_own_writes_and_the_later_pieces_still_run` (the test drops the first piece's command buffer, as the GPU would fail it: no real GPU failure is made), `heap_set_tests::the_next_piece_of_a_split_submission_attaches_the_heaps_again`.

### The G-buffer's shards: a mesh program's first-lane read was each host wave's (#517)

With the world drawing, the G-buffer held long fans and sheets on every kind of mesh geometry
(characters, cars, buildings): some triangles right, others spread from a point. They were there
before lighting. The common G-buffer mesh programs are wave64 NGG groups of 128 threads, and their
threads are console lanes (`lane_index_at`), so each 32-lane host wave is half a console wave.
They take wave-wide values with `v_readfirstlane_b32` (7 to 10 per program), several from values
that differ per lane: meshlets packed several to a group give each lane its own meshlet's vertex
and primitive counts. That lowered to `waveReadLaneFirst`, the host wave's own first lane, so lanes
32 to 63 of each console wave read lane 32's value, not lane 0's, and built their vertices and
primitives from the wrong meshlet.

A wave64 mesh program's `v_readfirstlane_b32` now reads the console wave's first active lane where
every thread runs the block once (`once_blocks`): each host wave finds its own first lane on and
that lane's value, its lane 0 stores the value and its lane 1 whether any lane was on, and after a
group barrier every thread takes the lower half's value if it had a lane on, else the upper half's
(`mesh_first_lane`, `halves.rs`; the same exchange #302 proposes for compute). Elsewhere the read
stays per host wave. Cost: two group barriers and 4 bytes of group-shared memory per thread.
Test: `export_tests::a_wave64_mesh_programs_first_lane_read_is_its_console_waves`. Over the
21,579-shader corpus nothing is newly refused or newly translated, and the output of 6,959 vertex
(mesh) programs changes. On an M3 Max (Series X, preview `b3c1a1b0`, `VICTORY_GUESS_GRAPHICS=1`),
G-buffer dumps from 140 to 290 s show no fans, where every run before had them.

## Zero-count dispatches, draws and buffer blits

D3D12 treats zero-sized dispatches (`Dispatch`, `DispatchX` with thread counts), draws with zero
vertices/indices/instances/mesh groups, zero-width/height viewports, and zero-length buffer copies
or fills as no-ops, whereas Metal's validation layer asserts on `dispatchThreadgroups` with a zero
grid dimension, `fillBuffer`/`copyFromBuffer` with a zero byte length, and `drawPrimitives`/
`drawIndexedPrimitives` with `instanceCount == 0`. `NativeList` now skips recording empty direct
commands (after checking the bound pipeline), and `victory-metal` skips encoding zero-sized direct
dispatches, blits, draws and non-positive viewports (tests: `victory-metal`
`zero_sized_dispatch_and_blit_do_not_fail_validation` and `zero_count_draws_do_not_fail_validation`,
`victory-gpu` `native::tests::zero_count_commands_are_not_recorded_and_still_check_pipeline`).

## Described pipeline rectangle-list draws complete their outputs

The earlier fallback drew each three-corner described rectangle as one `Triangles` primitive.
It avoided the guessed pipeline's four-vertex strip convention, but covered only half of each
lighting tile. `Options::rect_list` now has a described-vertex path: after lowering, it replays
all control flow for console vertex IDs `3r`, `3r+1`, `3r+2`, with the original instance ID in
each evaluation. Exports are collected as SSA values through branches and loops. Six host
vertices select the original triangle and its completion. `emit::rect::complement` is shared
with `rectangle_gs` and emits both triangles with matching winding. Described lists use the
supplied p0 pivot, so the second triangle is `(p2, p1, p1 + p2 - p0)`, even after a transform
makes the parallelogram non-orthogonal. The geometry path retains its right-angle inference.
Every float output, including interpolants and all four position components, is completed;
integer outputs retain a stored corner as in the geometry
path. The export loop in `lower.rs` still computes values into `ready` before consecutive stores.

`glue::pipe` caches rectangle variants separately, including target formats, and requests the
vertex shader's existing `native_rect` cache only for described vertex stages. Ordinary draws
and mesh dispatches retain their own variants. `Topology::Rectangles` carries console counts
through `NativeList`. Metal expands direct records to `(count / 3 * 6, instances, first * 2,
first_instance)`. Its existing counted-indirect `gate` compute pass applies the identical
mapping to GPU-written records, with or without a count buffer, into private scratch buffers.
It preserves instance counts/base instances, suppresses records past the GPU count, and never
changes title records. Existing encoder fences and scratch-buffer hazard tracking order writers,
expansion and drawing. An incomplete trailing rectangle is omitted. Overflowing arguments or a
first vertex not divisible by three draw nothing; the vertex-ID tile convention starts at a
three-vertex boundary.

Vertex and instance IDs follow the existing ordinary-draw convention: `io::raise` maps console
v0/v3 to `Input::VertexId`/`Input::InstanceId`, and `lower::input` loads `SV_VertexID`/`SV_InstanceID`
directly, without adding either draw base. `gfx::encode_render` follows Apple's installed
`metal_irconverter_runtime.h` helpers: direct arrays pass first vertex as `vertexStart`, first
instance as `baseInstance`, and both in the converter's slot-4 draw arguments. Indirect draws
bind the same record for both consumers; counted draws use the gated record for both.

Offline conversion of the hand-assembled fixture with Metal Shader Converter 4.0b3 confirms
that both ordinary and rectangle shaders begin with `SV_VertexID = air.vertex_id - air.base_vertex`
and `SV_InstanceID = air.instance_id - air.base_instance`. Ordinary arrays starting at vertex 3
therefore expose IDs starting at 0. For rectangles, native IDs `2*first + j` become `j` after
subtracting `2*first`, and the replay uses `r = j / 6`, console IDs `3r..3r+2`. With first vertex 3,
Metal IDs 6..11 become replay IDs 0..5 and complete tile 0, exactly as ordinary IDs 0..2 describe
its first triangle. The original test's tile-1 expectation was wrong; no runtime change is
needed. Indexed ordinary controls use indices 0..5 and a nonzero base vertex: Metal adds the base,
then the converter removes it. Rectangle replay preserves the original instance input in all
three evaluations, so one instance with `first_instance = 1` still reads v3 = 0. These are facts
about the current host mapping, not claims about undocumented console draw-base registers.

Every rectangle argument set has the following expectation, for direct, indirect and accepted
counted-indirect draws alike. Ranges below are inclusive; complete tiles are the shader's `id / 3`.

| Console arguments | Expanded Metal arguments | Replay SV_VertexID | Complete tiles | Instance rows |
|---|---|---|---|---|
| `[6,1,0,0]` | `[12,1,0,0]` | 0..11 | 0, 1 | 0 |
| `[6,1,0,1]` | `[12,1,0,1]` | 0..11 | 0, 1 | 0 |
| `[4,2,3,0]` | `[6,2,6,0]` | 0..5 | 0 | 0, 1 |
| `[4,2,3,1]` | `[6,2,6,1]` | 0..5 | 0 | 0, 1 |
| `[5,1,0,1]` | `[6,1,0,1]` | 0..5 | 0 | 0 |

The last three cases discard their incomplete tail. The first two culling configurations retain
both triangles; the reversed back-face configuration retains none. With GPU count 1, record 0
uses the table above and record 1 (`[6,2,0,1]`) becomes all zeros. If that gate fails, its two tiles
and two rows paint outside every accepted case when visible. Changing only base instance would
redraw the same row and hide that failure. Both original argument records and the count stay
unchanged in title memory.

Guessed pipelines keep their fetched-attribute strip expansion. That mode reads three attributes
before executing the program and is only correct for affine vertex operations; it cannot complete
a vertex-ID-only shader. Described shader-pulled inputs are replayed with each console ID.
Ordinary stage-in attributes cannot be fetched for another vertex by a DXIL vertex invocation:
those rectangle variants were refused, and are now drawn as strip instances ("Described
rectangle lists with stage-in attributes" below). Indexed rectangles still need index fetching
and remain dropped.

### Described rectangle lists with stage-in attributes

A described vertex shader whose attributes come through the input layout (`POSITION`,
`TEXCOORD` and so on in its signature, fetched by Metal's stage-in function) cannot be replayed
for the two other corners in one invocation as a vertex-ID program can: the invocation has one
vertex's attributes. `Options::rect_list` now gives such a program the three corners the way a
guessed pipeline's rectangles get them, through the vertex descriptor
(`emit::rect::expand_stage_in`, `Module::rectangle_strip_values`):

- Every attribute the program reads is declared three times: as it is, and for corners 1 and 2
  with the corner in the top bits of the semantic index (`corner << RECT_CORNER_SHIFT | index`,
  shift 28). `Graphics::vertex_layout` (`state::rect_strip`) maps corner n to the same element n
  vertices further on, and steps every stream by instance with three times its stride: an
  instance is a rectangle. A layout with a per-instance element of its own is refused ("a
  rectangle list with per-instance vertex attributes").
- The whole program is evaluated three times (the same replay as the vertex-ID path, control
  flow included), copy n loading corner n's elements, with console vertex ID
  `3 * SV_InstanceID + n` (the converter's instance ID excludes the base instance, so IDs count
  from the draw's first vertex, as in ordinary draws) and console instance ID 0.
- Four host vertices, a triangle strip: the right-angle corner (opposite the longest
  `SV_Position.xy` side, the rule of `right_angle`; `v1` for ties and without a position),
  the next two corners in the list's order, and their sum less the first for every float output
  (an integer output keeps a stored corner). The strip's two triangles face as the list's
  triangle does, so culling is the list's. This path infers the corner rather than taking `p0`
  as the vertex-ID path does: a rectangle the title drew through a guessed pipeline stored top
  left, bottom left, bottom right ("Rectangle-list corners" above), the tiled lighting's are top
  left, bottom left, top right, and the corner opposite the longest side gives the rectangle's
  own fourth corner for both. Which order these pipelines' vertex buffers hold has not been
  read in a run.
- The host draws them as it draws a guessed pipeline's rectangles: `Binding::rect_strip` (set
  in `Title::make_render` from the vertex shader's inputs) makes `glue::graphics_inner` choose
  `Topology::TriangleStrip`, a direct draw is `(4, vertices / 3, 0, first / 3)`, and an indirect
  one is `DrawCall::Rects`, whose record the backend's gate rewrites on the GPU.

Shortcuts, as in the guessed path: the title's instance count is not drawn (a direct draw
draws each rectangle once; an indirect record with an instance count other than 1 draws
nothing), and the stream's stride is the layout's extent, as for every described pipeline, not
the stride of the bound vertex buffer view.

Tests: `victory-shader` `emit::rect_tests::stage_in_rectangles_declare_three_corners_and_complete_their_outputs`;
`victory-gpu` `native::state::tests::a_described_rectangle_list_reads_three_corners_per_instance`,
`native::tests::rect_tests::stage_in_rectangle_lists_cover_their_rectangles_as_two_triangles_do`
(every pixel, right angle at each stored corner, against the same rectangles drawn as two
triangles each, culled faces included),
`stage_in_rectangle_lists_draw_from_a_first_vertex_and_from_gpu_records` and
`texture_tests::described_stage_in_rectangle_lists_are_drawn_as_strip_instances` (the draw the
list methods record). The programs are `victory_shader::native::synthetic::rect_vertex` and
`rect_pixel`. `victory translate --sets <file> <containers>` makes the host pipelines of
listed shader sets without the title (`native::offline`; the layout and targets are stand-ins).

### The page table in described graphics pipelines

A described vertex or pixel shader that reads title memory at an address it computes
(`HostShader::memory`) was refused ("reads title memory through the page table in a graphics
pipeline"): only compute, mesh and guessed pipelines were given the table. The draw path
already binds it for either stage of any translated pipeline (`NativeHost::prepare`:
`memory_args` for the vertex stage's argument block and again for the pixel stage's, the
table's buffer kept with the submission's `Prep`), so the refusal is lifted
(`shaders::gfx_page_table`). Tests: `native::tests::addr_tests::described_vertex_and_pixel_shaders_read_the_pool`
(both stages, and again after a remap) and
`a_page_table_lasts_until_the_gpu_ran_the_draw_submitted_with_it`
(`synthetic::memory_pair`).

Tests use shared hand-assembled programs in `victory-shader/tests/programs/rect.rs`, never game
instructions. `emit::rect_tests::vertex_id_rectangles_complete_position_and_interpolants` checks
that live output expressions contain the fourth-corner sum and difference. The CPU module test
`replay_keeps_loop_phis_conditional_exports_and_instance_ids` evaluates all six output vertices
across two sheared parallelograms and two instance IDs, with a loop and separate return paths.
`state_tests::vertex_id_rectangle_lists_cover_both_triangles_direct_and_indirect` checks every
pixel's coverage and UVs, instancing/base instance, nonzero first vertex, incomplete tails,
winding/culling, GPU-written arguments, counted suppression, and unchanged title records.
`state_tests::ordinary_vertex_and_instance_ids_exclude_draw_bases` uses every argument set above
with the same hand-assembled shader in ordinary direct, indexed, indirect and counted-indirect
draws, including first vertex/base vertex 3. It checks the supplied and absent complementary
halves of each tile against explicit expectations shared with the rectangle test.
`texture_tests::described_rectangle_lists_select_the_expanded_pipeline_direct_and_indirect`
checks described stream selection, separate cached variants, direct/indirect agreement, and
switching back to ordinary triangles. The revised GPU tests and lighting appearance still
need verification on a Metal device.

### Dual-source conversion on every render entry path

`RenderPipelineDesc::needs_dual_source` combines the explicit hint with `Blend::second_source`
from the blend states. Both vertex and mesh pipeline conversion use it, including asynchronous
compiles and diagnostic library dumps. This fixes direct backend callers such as
`state_tests::a_second_source_colour_blends`, which set Src1 factors but leave the hint false.
The converter's existing `IRCompilerSetDualSourceBlendingConfiguration` switch and distinct
library-cache key are reused. No DXIL output rewriting is added. The test now covers synchronous
and asynchronous creation, and the same pixel shader without Src1 factors remains an ordinary
conversion. GPU verification remains pending.

## Texture copies on the native Metal host

`CopyResource` between textures and `CopyTextureRegion` (subresource-to-subresource, buffer
footprint-to-subresource, and subresource-to-buffer footprint) now record `BlitOp::CopyTexture`,
`BlitOp::CopyBufferToTexture`, and `BlitOp::CopyTextureToBuffer` on `Pass::Blit` and encode them
into `MTLBlitCommandEncoder` in order with adjacent GPU work (format casting via
`newTextureViewWithPixelFormat` where formats differ within a castable family; depth/stencil and
`B4G4R4A4_UNORM` buffer transfers still fall back to `dropped_op` rather than tripping Metal
validation). Previously all texture copy calls incremented `texture_copies` (`DROPPED_KINDS[3]`)
and left destination textures empty (tests: `victory-metal`
`texture_blit_ops_copy_between_textures_and_buffers` and `victory-gpu`
`native::texture_tests::copy_resource_and_copy_texture_region_run_on_the_gpu`).

What the world needs on top of that (`fix/texture-copies-port`):

* **Formats no view joins** but D3D12 copies between go through a scratch buffer of the host's
  own, texture to buffer to texture: plain texels against compressed blocks of the same byte size
  (one texel a 4x4 block; the world copies `R32G32B32A32_UINT` into BC3 and `R32G32_UINT` into
  BC1, a GPU encoder's output), and a depth plane against a plain 4-byte format
  (`victory_metal::gfx::direct_copy` decides; the region given is in source texels, the
  destination's is scaled). The checks sit in `glue::copy_formats` and `glue::dest_size` too, so a
  copy the host cannot do is refused at record time and counted, not skipped silently by the
  encoder.
* **Depth and stencil to and from buffer rows.** A `D32FloatS8` texture moves its 4-byte depth
  plane (`MTLBlitOptionDepthFromDepthStencil`); `D32Float` and `D16Unorm` copy as they are. A
  footprint naming both planes in one element (`D32_FLOAT_S8X24`) is still refused; the rows of
  a depth plane come as `R32_TYPELESS` and the like. Rows and texture must have texels of one
  size (`glue::rows_match`).
* **`ResolveSubresource`.** Host textures have one sample, so a resolve copies what both
  subresources hold (the console clips a larger source to the destination, as the D3D12 host
  does).
* **The destination is the GPU's** (`Title::gpu_written`), as a render target's is: the CPU-side
  sync (`sync_keys`, fed by the scanner and the hot and blank probes) never fills it from title
  memory again, which holds none of what the copy wrote. A sampled texture not uploaded yet still
  takes its first upload at that submission, before the copy runs, so a region copy keeps the
  rest. Guess, marked in `textures.rs`: a title does not refill a copy's destination from the CPU
  later; if one does, that write is not seen.
* **Counters.** "native draws so far" has `copies_recorded` next to `texture_copies` (refused);
  with `VICTORY_TRACE_TARGETS=1` the frame line has `copies=` (since the last present) and each
  kind is logged once ("a texture copy (first of its kind)"). A refused copy warns once per
  operation and pair of title formats ("a texture copy refused (first of this kind)").

Tests (`victory-gpu`, `native::texture_tests`, each failing before): `copy_resource_copies_a_texture_on_the_gpu`
(and its destination keeps the copy when its title memory changes),
`copy_texture_region_moves_plain_texels_into_compressed_blocks`,
`resolve_subresource_copies_what_both_hold`, `depth_stencil_rows_go_in_and_out_as_the_depth_plane`.

## Depth textures written through unordered access: the writable twin (native host)

The title writes some depth textures from compute shaders and then uses them as depth: its
material depth (`tiled_lighting:CS_GenerateMaterialMasks` stores `float(material) * 0x37800080`
per texel into the depth plane of a 16-bit depth with stencil texture, console format 118, and
the tiled lighting draws - `VS_TiledLighting` with one `TL_PS_PBR_MATERIAL_*` pixel shader per
material - rasterise at that same depth with the test EQUAL and no depth write, into the HDR
target), its shadow-map copies (`shadowSmartBlit:CS_DepthCopy`, 16-bit depth) and its upscaled
depth (`postfx:CS_DepthUpscale`, 32-bit). Metal's depth textures take no shader writes, so on the
native host those stores were lost: the material depth stayed as cleared, no lighting draw passed
its depth test, and the HDR target held emissive pixels only (a black window with a full
G-buffer). The D3D12 host has had the fix since decision 0007 (`crates/victory-gpu/src/twin.rs`);
`native/twin.rs` is the same design on the native host:

- `Textures::realize` tells the host which textures are depth (`NativeHost::register_depth`).
- The first unordered access view of one (`NativeHost::mirror`, `twin_plane`) makes its twin: a
  colour texture per plane (depth, then stencil), and the view's heap entry shows the plane the
  view names (word 3 of a 2D view) instead of the depth texture.
- At submission (`NativeHost::twin_copies_before`) each command's uses are found: the depth
  side as its depth target, as a texture copy's source or destination, or through a shader
  resource view in a table it binds; the twin side through an unordered access view in one.
  Where the side a command needs is the stale one, a blit pass before it copies each plane
  through a host buffer (`BlitOp::CopyDepthPlane` names the plane of a combined format).
  `twin_copies` in the "native draws so far" line counts them.

Differences from the D3D12 twin, and shortcuts, are listed at the top of `native/twin.rs`: the
twin's depth plane is the host plane's own texel (32-bit floats for console format 118), so a
value stored through a 16-bit view is not rounded to 16 bits; level 0 of slice 0 only; shaders
that index the heap themselves move nothing. Test: `victory-gpu`
`native::tests::state_tests::depth_a_compute_shader_writes_is_what_draws_test_equal_against`.

The tiled lighting draws are rectangle lists (topology 17) of a described pipeline whose vertex
shader takes everything from the vertex id, executed indirectly. These measurements preceded
output expansion and showed only half of each tile. See "Described pipeline rectangle-list draws
complete their outputs" for the implementation now awaiting Metal and game verification.

`VICTORY_TRACE_FLOW_DRAWS=1` (with `VICTORY_TRACE_FLOW`) adds a "flow: draw" line for every
captured draw into a set of targets with an HDR colour target (DXGI 10 or 26): shaders, the
call (an indirect record's values as title memory has them), targets and views, and once per
pipeline its depth, stencil, cull and colour state ("flow: draw pipeline state"); after the
capture, "flow: late draw texture" gives level 0 of up to 400 distinct textures those draws
named, including placed views (share of texels not zero, distinct texels, the OR of all texels,
the largest value of an HDR format). Placed views include their host key in the trace:
`sN.M placed tex 0x<key> at 0x<address> fmt F WxH mip m` (or `uN.M` for unordered access).
Their late statistics follow texture aliases and use the placed format, with the view's
level-0 extent when there is no resource object. The R32_FLOAT-only "flow: late texture" trace
also accepts placed keys; extra mip statistics still require a resource description.

### What the tiled lighting still lacks (state of 2026-11-27)

Found with the flow trace, in order (runs n45 to n47 of the port's notes):

1. The material depth: fixed by the twin above. Its plane then holds 1.0 where there is no
   geometry and `material * 0x37800080` elsewhere, and the 7x4 tile masks
   `tiled_lighting:CS_MaterialTiles` makes from it are filled.
2. The sun: `VS_TiledLighting` draws a material's sunlit pipeline (`TL_PS_PBR_MATERIAL_*`) only
   in tiles where its third mask (R8, 7x4, from `tiled_lighting:CS_ShadowRevealTiles`) is above
   zero, and the `TL_PS_NoDir_*` pipeline where it is zero. That mask is reduced from the sun
   shadow mask (R8, the size of the view), whose only writers seen are the tiled cascade shadow
   shaders (`cascadeshadows_rendering:CS_ShadowRenderTiled*`, fed by
   `cascadeshadows_classify:CS_ShadowUnifiedClearRaster`, `CS_CalcRasterClassificationListCounts`
   and `CS_WriteRasterClassificationResults`). Their thread groups are 16x16 or larger, four or
   more console waves, and the translator refuses them on a 32-lane host ("a cross-lane
   operation between host waves in divergent code"; the D3D12 host's translator refuses the
   same ones, "console wave64 lanes in a group of more than 64 threads"). So the mask stays
   zero: no sunlit pipeline draws anywhere. The title makes no `ClearUnorderedAccessView*` call
   in these frames (those calls are now run, see `glue::clear_unordered`, but were not the
   cause). `VICTORY_DEBUG_FILL_INPUT=5741294cf872ffb9:0.95:255` fills the shadow mask with "lit"
   before `CS_ShadowRevealTilesInitial` each frame, to stand in for the refused pass.
3. The no-sun pipelines do draw, and add next to nothing (values around 1e-4 in 0.02% of the
   HDR target): why the ambient and local light they should give is missing is not known.
4. The half-tile coverage observed here now has an implementation fix, pending GPU validation:
   described rectangle variants replay the vertex body for all three IDs, complete the outputs,
   and expand direct and GPU-written indirect draw arguments. See "Described pipeline
   rectangle-list draws complete their outputs". This does not address the missing lighting
   contributions in the other items.

`ClearUnorderedAccessViewUint` / `...Float` on the native host (`glue::clear_unordered`,
`NativeHost::unordered_clear_target`): a texture view's level is cleared as a render pass's
load action if the texture is a render target too, a depth texture's on its twin's plane, a
buffer view is filled when the value is one byte repeated. A texture that is unordered access
alone is not cleared (warned once). Test: `victory-gpu`
`native::tests::state_tests::unordered_access_clears_write_the_view`.

`list::tests::unordered_access_clears_have_the_same_slots_in_both_layouts` also checks the
unchanged clear/discard slots in old and new list tables. Its release-build failure at
DiscardResource was a function-address comparison, not a slot mismatch: the native test binary
contained two codegen copies of the empty `ignored_state` function. The assertion now compares
the stored discard entry with the same table's ignored root-signature entry, avoiding a fresh
function-pointer coercion in the test's codegen unit. The runtime tables are unchanged.

More trace switches (all with `VICTORY_TRACE_FLOW`): `VICTORY_TRACE_FLOW_SNAP=<hash>,...`
copies the first colour target on the GPU after the 1st, 30th, 60th, 90th and 120th captured
indirect draw of a pipeline with one of these stage hashes ("flow: target as the GPU had it";
`VICTORY_TRACE_FLOW_SNAP_AT=<n>,<n>,...` names other draws, at most 16, and with pixel shader
hashes the count is of those pipelines' draws alone). Compute hashes instead copy up to four
distinct table UAV textures immediately before and after the first captured dispatch per hash,
including direct, thread-count and indirect dispatches. An indirect execution snapshots its
first recorded dispatch, with any count-buffer decision still made by the GPU. Copies use
level 0 / slice 0, accept at most `1 << 21` texels per texture, and skip depth, block formats
and textures that cannot be copied. Separate blit passes split compute batches in command
order. The late "flow: target as the GPU had it" lines name `before compute <hash> uN.M` and
`after compute <hash> uN.M`, with texel statistics, HDR maximum and grid. A dropped or refused
first dispatch logs "flow: snapshot dispatch was not encoded" with its hash and state instead
(a zero-sized direct dispatch is also reported this way). Compute dispatches do not advance
the draw counter or use `_SNAP_AT`.
`VICTORY_TRACE_FLOW_IMAGES=<dir>` (a folder that exists) writes slice 0 of every texture the late
statistics read as a picture, `late_<address>_f<format>_<w>x<h>.ppm`: R9G9B9E5 (also the R32_UINT
objects the title samples as such) and the HDR formats tone-mapped (`v / (1 + v)`, gamma 2),
single channels as grey; textures under 16 texels a side are left out. With it the inputs of the
lighting draws and the outputs of the compute passes named can be looked at, not only counted.
`VICTORY_TRACE_FLOW_TEXTURES=<hash>,...` adds every texture those compute shaders name to the
same late statistics, including placed views, sharing the 400-texture cap with draws;
"flow: late twin plane" gives each twin plane (a material depth's most common
values are its material numbers); `VICTORY_TRACE_TWIN=1` logs each twin copy and the kind of
command it precedes.

## The opening cutscene's outfit: placed copies that are nulled or late (27 November 2026)

The fault: in the opening cutscene the character's top is the wrong colour, and which wrong
colour depends on `VICTORY_COVERED_CLEAR`. NOT FIXED. Runs O1 to O5 (same scene, G-buffer
albedo dumps and window shots). It is a texture fault, not a mesh one: the top has the same cut
and the same pale double seams in the cutscene and at the dormitory window; only the albedo
under the seams differs between runs.

| | covered-clear on (O1; the default) | `=0` (L5, O3, O4, O5) |
|---|---|---|
| cutscene top | exactly black (0, 0, 0) over the whole cloth; a second character's face black too | orange, textured |
| shirt at the window | dark red-brown with the print | orange with the print |
| dormitory walls, bunks | one wall black, bunks white in some views | off-white, blue |

Neither top is what the console shows (the user's word; what it does show is not known here).

What was measured (`VICTORY_TRACE_STALE`):

* Exact zero in the albedo is a null heap entry: with covered-clear on, a placed copy another
  placement covers has its entries cleared although the title samples it. The exemptions
  (pairs the title places again) do not catch every such view. The earlier reading that the
  switch gave the cutscene its right outfit was most likely this nulled look.
* Entries do not freeze on a copy replaced at its own address: of 16,196 copies forgotten that
  way in a run (6,904 while an entry showed them) at most 4 stayed shown, by 4 entries; the
  title writes those entries again.
* Live copies follow their memory, but late: the scanner's round over a world's watched copies
  takes 6 to 10 s (1 s in the menu).
* A placed texture's key is its address and description, not the texture. The title's
  allocator gives a freed block to the next texture of the same size, and the description
  placed there is the same key: 67,656 placements of a description whose copy was live in 480 s,
  12,750 of them over other bytes than the copy held. Until the scanner comes round the host
  shows the texture that was in the block before.
* The colour of tinted materials goes through small colour tables (R8G8B8A8 sRGB, 13x1 to
  2051x1, placed in ordinary heap memory) that the title packs on the GPU into 64-wide targets
  (one row an instance; 64x128 and 64x150 in the target dumps).
* The title compresses textures on the GPU while the cutscene starts: `CopyTextureRegion` from
  RGBA32_UINT (and RG32_UINT) textures into BC7 sRGB, BC3 and BC1 ones (the `VICTORY_TRACE_TARGETS`
  line "a texture copy (first of its kind)"), the first into BC7 sRGB a second before the
  cutscene's first frames. The destination is a resource object whose host texture is the
  GPU's from then on. NOT CHECKED, the next thing to look at: whether the title samples those
  results through placed views of the same memory. A placed view has a key and a copy of its
  own, filled from title memory, which on the host never receives what the GPU wrote (the
  case `Title::alias_placed` solves for R9G9B9E5 views over R32_UINT objects only): it would
  show what the memory held before, which fits an outfit composed at run time coming out as
  the plain texture.
* The title wrote no shader-resource view with a minimum LOD clamp above 0 in these runs (run
  O2, with upstream's 64288c97 ported for the measurement and taken out again), so that clamp
  is not part of this fault.

What changed: nothing by default. Two things were tried and are behind switches.

* `VICTORY_COVERED_CLEAR=0` as the default (upstream's rule: no entry of a view the title may
  sample is cleared; a covered copy stays, filled from title memory, until no entry shows it).
  The albedo is then right wherever it was looked at (shirt orange with the print, bunks and
  frames blue, walls off-white: O2 +125 s, O3 +97 / +108 s), at about 3 GiB more copies
  (10.7 GiB over 4.5 GiB of title memory at +8 min, against 7.6 to 8.3 GiB; GPU "in use" peak
  14.8 GiB against 14.1). TAKEN BACK: on this build all three warm runs with it (O3, O4, O5)
  had 5 failed command buffers ("Caused GPU Hang Error") within four seconds as the opening
  cutscene's first frames were drawn (+93 to +108 s), and the cutscene then stayed on one
  camera for the rest of the run: the prison never came. The same switch ran clean before the
  mesh-fit change (L5) and on a cold cache (O2), and the default ran clean in n87 and with one
  failure in O1. Why the hang comes is not established (more memory in use at that moment is
  the one known difference: 14.1 against 13.0 GiB at +105 s); the first failure follows the
  title's first `CopyTextureRegion` into a BC7 sRGB texture by about a second in O4.
* `Title::placed_again` (from `Title::texture_placed`), only with `VICTORY_PLACED_AGAIN=1`: a
  placement of a description whose copy is live compares the copy with memory at once (whole
  up to 64 KiB, by its probe samples above), has it read again at the next submission if the
  bytes differ, and keeps it probed for the next `HOT` submissions. Off by default: it was on
  in O3 and O4 only, together with `VICTORY_COVERED_CLEAR=0`, so no run shows what it does to
  the picture on its own; and it writes new contents into host textures that command buffers
  in flight may still use (the safe form gives new contents a new host texture and writes the
  entries again). Test (of the rule, with the switch on):
  `mirror_tests::a_description_placed_again_over_other_bytes_is_read_again_at_once`.
* `VICTORY_TRACE_STALE=<seconds>` (above).

Still open besides the outfit: the storage. The copies stand over less than half their size in
title memory (descriptions of one texture at several sizes, placed over each other); sharing
one host texture among the descriptions of one chain would take the cost of keeping covered
copies away.

## Interior lighting after the merge: three causes (27 November 2026)

Found from the flow trace of runs L1 to L3 against the pre-merge run n61 (same camera).

**1. Placed R9G9B9E5 views that did not share their R32_UINT object.** The title writes its
indirect light as integers through R32_UINT objects (compute UAVs) and samples it through
R9G9B9E5 views placed at the same address. `Title::alias_placed` shared the object's host texture
only when the two descriptions had the same size and layout, and only at the view's first
sighting. Six 853x480 views are described with another tile mode and size than their object
(object 1,835,008 bytes, swizzle 0x1b; view 1,658,880 bytes, swizzle 0x5): they got a copy of
their own, which only title memory fills and the GPU never writes, and read zero. Among them the
view the tiled lighting's pixel shaders read for indirect diffuse and the history its temporal
resolve reads back (`indirect_diffuse_lighting` `CS_ScreenProbes_TemporalResolve`,
`sr_denoising`), so the room had no bounced light. Now a view shares an object of the same
memory and extent (`TextureInfo::shows_placed`: dimension, width, height, layers, samples)
whatever levels or tile mode the descriptions give (the texture is the GPU's either way, and a
view's levels are cut to the object's); the newest object wins; and a view met before its object
exists, or sharing an older object there, moves when the object is made
(`Title::alias_placed_late`, from `texture_created`). `Title::shared` holds every view of an
object with its description. The log line "a placed R9G9B9E5 view shares an R32_UINT texture"
gives the order and, where the descriptions differ, how. Tests: `texture_tests`
`a_placed_view_described_with_other_levels_or_tiling_shares_the_objects_texture`,
`a_placed_view_moves_to_an_object_made_after_it`.

**2. Covered copies cleared while in use: the exemptions had a cap.** `VICTORY_COVERED_CLEAR`
(default on) gives up a placed copy another placement covers by clearing the heap entries that
show it, on the guess that they are stale, and keeps its records null until the title places the
view again. The title places both views of very many overlapping pairs again and again (10,795
reverse displacements within five minutes of the prologue), which is the evidence that both are
in use; but only 4,096 pairs could be exempt, and every pair left out was cleared by turns, one
of two live textures null at any time. Materials read null textures: the G-buffer's albedo lost
the colour of painted and tinted surfaces (walls and window frame black; runs n80, L1).
Now every reverse displacement exempts its pair (`CoveredHistory`: no cap; the pairs of views
released with their pool are dropped, `CoveredHistory::forget` from `release_placed`), and the
evidence is taken as early as it comes: a view placed again while it is covered and its copy
still resident exempts the pair before either is cleared (`Title::texture_placed`), and so does
a `CopyDescriptors` of its record (`Title::copied_while_covered`, from `glue::mirror_in`; one
already given up is made again, `Title::placed_view`). Internal revival (table checks,
`realize`, `keep_named`) still brings nothing back, so the feedback loop described under
"Replaying descriptor content" (upstream-integrations.md) stays closed. Run L4: 13,939 pairs exempt, walls and door frames
right again. The texture trace line gives the pairs exempt now, the copies kept or made again in
the last second, and the pairs exempt that way.

What is still wrong, either way of the switch (runs L4 and L5, same build but for the switch):

| | on (default; L4) | `=0` (L5, L2) | console |
|---|---|---|---|
| character in the opening cutscene | the cutscene's outfit (dark red top), ponytail drawn | the inmate shirt's texels (stale), no ponytail | cutscene outfit (user) |
| dormitory bunks | untinted (white) | blue | blue |
| dormitory walls, ceiling | right; one view with ceiling and a wall black (L4 +408 s) | right | off-white |
| copies / GPU memory at +8 min | 7,584 MiB / 13.4 GB | 10,055 MiB / 15.1 GB | |

So with the switch on some views the title still samples are nulled (never placed or copied
again, so nothing the host sees says they are in use), and with it off some views show texels
older than the title's memory. Not established: which mechanism keeps the stale texels. The
facts found: a covered copy that waits (switch off) stays in `textures` and in the scanner's
watch, so its content does follow title memory; but a description replaced AT ITS OWN ADDRESS by
another (`Title::texture_placed`, 17,502 times in run L5, 1,568 of them by a description that
was there before) is forgotten with its heap entries retained: they keep the old Metal texture,
which nothing watches or uploads any more. Before the merge those entries were cleared at forget
time and a record met again got a new copy from current memory. The rule to aim for: a view an
entry still shows is neither nulled nor frozen: its copy lives and is filled from title memory
(as the console's view reads whatever the memory holds now) until no entry shows it; the storage
that costs is what sharing one host texture among the descriptions of one chain would save (the
copies stand over 3,462 MiB of distinct title memory). Not written yet.
Tests: `mirror_tests`
`covered_clear_exempts_views_the_title_keeps_placing_before_either_is_cleared`,
`covered_clear_makes_a_copy_again_when_the_title_copies_its_record`,
`covered_clear_keeps_a_copy_whose_record_the_title_copies_first`;
`textures::tests::covered_clear_history_is_bounded_and_keeps_exemptions`.

**3. Draws with no render target were dropped: no local light was ever found.** Older than the
merge. `deferred_tiled:TiledPixelTechnique` rasterizes the light volumes (point, spot, capsule
and quad proxies; the title picks the `_conservative` pair when the device reports conservative
rasterization) with no colour and no depth target, into a viewport of the lighting's tile grid
(27x15 at 853x480). The pixel shader (`ps_light_proxy_conservative`) ORs each light's bit into the
light cluster buffer with `buffer_atomic_or` (27x15 tiles, 32 depth slices, 13 words a cluster)
and keeps screen bounds with atomic minima and maxima. `CS_ComputeDerivedLightClusters` and
`CS_PrescalarizeLightLoop` read that buffer, and every tiled lighting pixel shader reads the
prescalarized mask. The host dropped a draw without a target at submission, and Metal's
`encode_render` skipped a pass without attachments as writing nothing, so the buffer stayed as
`CS_ResetTilesMask` left it and the mask said "no lights" (0xffffffff in slice 0) for every tile.
Now a draw whose pipeline was made for no target (`GraphicsBackend::render_pipeline_targetless`)
is kept (`NativeHost` submission), and Metal encodes its pass without attachments: the extent is
what the draws' viewports cover (D3D12 has no other bound either), and a draw whose pipeline and
pass disagree about having targets is dropped alone. A draw with no target of a pipeline that has
target formats (targets the host cannot represent) is dropped as before.
Metal has no conservative rasterization. Such pipelines and passes use four raster samples
(`gfx::targetless_samples`): the pixel shader runs once for a pixel any sample covers.
// shortcut: a primitive crossing a tile between all four sample positions is missed.
Test: `heap_tests::a_draw_with_no_render_target_runs_and_writes_through_its_unordered_view`.

## Upstream integrations

What each merge of upstream `main` had to reconcile with this branch, the follow-ups to those
merges and "Replaying descriptor content" are in [upstream-integrations.md](upstream-integrations.md)
(moved there to keep this file under the asset policy's size limit).

## Output stores follow their values (#181)

The export lowering (`Lower::export`) makes every channel's value first and then emits the
`storeOutput`, `storeVertexOutput` or `storePrimitiveOutput` calls of the export back to back. It
used to store each channel as soon as its value was made, so a float cast or a 16-bit conversion
of the next channel sat between two stores of one output. Apple's Metal Shader Converter gathers
the component stores of one output into a vector at the first of them, and the library it wrote
then used that later value before its definition: `metal-as` refuses such a module ("Instruction
does not dominate all uses"), and Metal's compiler failed on mesh programs whose outputs a pixel
stage reads. Only the order of instructions inside the export's block changes, so the DXIL of
most programs with exports differs byte for byte from before while what they compute does not.
Tests: `emit::export_tests` (the order, for pixel, vertex and mesh programs) and
`native::mesh_tests::a_converted_mesh_program_with_run_time_parameters_is_valid_ir` (a converted
mesh program listed with `metal-objdump` and assembled again with `metal-as`; skipped without the
converter or the Metal toolchain).

## Vertex-ID rectangle lists (#360)

When `Options::rect_list` translates a guessed vertex program whose `Reg::V(0)` (`SV_VertexID`)
input is read outside the ignored vertex-index operand of a `VERTEX_TABLE` stage-in fetch
(`Lower::rect_vertex_id`, `emit/lower/rect.rs`), the program has no fetched position from which
`Lower::vertex_fetch` alone can extrapolate the fourth corner, and strip instances past the first
would otherwise see `SV_VertexID = 0..3` again. `Lower::run_rect_by_id` lowers the program body
three times in one invocation - with `v0 = 3 * SV_InstanceID + 0..2` and `v3` (`SV_InstanceID`)
fixed at `0` as on the console's non-instanced rectangle list - finds the right-angle corner
opposite the longest `SV_Position.xy` side, extrapolates the missing fourth corner `p + q - r`
across every exported float channel (keeping bitwise-equal shared corner values exact), and emits
the `storeOutput` calls back to back after all values are computed. Programs with unordered-access
writes are refused rather than replaying side effects.

Tests: `victory-shader` `emit::export_tests::a_vertex_id_rect_list_export_makes_every_value_before_its_first_store`,
`victory-gpu` `native::tests::mesh_tests::a_rectangle_of_a_vertex_id_program_covers_half_its_rectangle`
(64 of 64 texels) and `vertex_id_rectangle_lists_draw_half_tiles_multiple_rects_and_interpolated_params`
(32 of 64 half-tile, multi-rectangle direct and indirect draws, and interpolated `TEXCOORD` across
the fourth corner).


## Mip-aware texture probes and pool-coalesced partial reads (#179)

In GFX10 `Addr2` layouts (`Layout::tiled` and `Layout::linear`), mips are packed smallest-first:
`[0..64 KiB)` holds the mip tail (with bytes `0..1024` left as zero padding for 2D surfaces),
followed by coarse-to-fine standard mips, with mip 0 occupying the top ~75% of the range. When
world streaming maps physical pages for coarse mips while fine mips stay unmapped (`NO_ACCESS`):

* `probe_nonzero` previously checked only `(size / 2) & !4095` (inside mip 0), missing coarse-mip
  writes into blank textures until the scanner's round; `probe_read` sampled `0..256` (zero tail
  padding) and seven offsets mostly inside mip 1 and mip 0, so coarse-mip updates left
  `sampled_sees_writes = false` and forced immediate whole-texture re-reads (`every = 1`, up to
  `WHOLE_BUDGET = 8 MiB` per submission). `probe_nonzero` now also checks the coarsest and
  first-tail mip centers on multi-mip layouts, and `probe_read` adds one `256`-byte center sample
  per mip level (`Layout::offset` with XOR and pipe-bank XOR applied), while resetting `skipped`
  whenever a whole read runs.
* `PoolTable::read_mapped_with` coalesces adjacent mapped title-address pages across pools and
  out-of-order 64 KiB physical pages into one `safe_read` per contiguous resident span and zeroes
  unmapped fine-mip gaps without `mach_vm_region` traps (`read_texture_chunk` also coalesces
  adjacent readable VM regions for non-pool ranges).
* `detile_changed` (`Tracked::uploaded_mips`) skips staging allocations, CPU detiling, and
  `replaceRegion` uploads for never-uploaded blank textures and all-zero non-tail mips (guess:
  fresh `MTLStorageMode::Shared` textures start zeroed; Metal does not document it), and sampled textures enter `WATCH` once their
  first submission read populates `seen` rather than being hashed twice at realization.

Tests (`victory-gpu`): `native::memory::tests::read_mapped_with_coalesces_adjacent_pages_across_pools_and_zeroes_gaps`,
`native::textures::tests::mip_aware_probes_catch_tail_and_coarse_mips_in_reverse_mip_layout`,
`native::textures::tests::read_texture_chunk_coalesces_adjacent_readable_regions`, and
`native::tests::texture_tests::streamed_mips_across_scattered_pool_pages_upload_each_step_without_whole_rereads`.


## World geometry drawn as shards (open)

The world's G-buffer base colour (1280x720, sRGB) is right for most meshes, but some are long
triangles fanning from a point, and thin streaks run to the horizon. Offline findings (27 November,
traced run of 3 world frames, `VICTORY_TRACE_PASSES`, Series S, M5 Pro):

- The pass trace dumps targets once a present, so it cannot say which draw made the shards. The
  G-buffer's 869 draws of those frames are 840 `ExecuteIndirect` mesh draws (one record each) and 29
  vertex draws, from 41 vertex and pixel program pairs; every dispatch of the window ran, and 135
  G-buffer mesh draws were dropped for want of a pipeline (`b94321581f232286` 126 times): missing
  meshes, not shards.
- The mesh programs are NGG groups of 128 lanes (two console waves). They read meshlet headers and
  16-bit local indices from heap views, quantised positions (24, 24 and 16 bits) from a buffer built
  around a root address, and pack small meshlets several to a group. Their vertex and primitive
  limits (128) are the host's. Nothing in the common program (`35d5616385a0a8f8`) was found wrong.
- Candidates, unproven: heap buffer views with a gap stay the null view and read zeros (40 logged in
  that run, 13 KB to 130 KB, at title addresses of streamed data); a 64 KiB title page not wholly in
  one mapping is a null page in the page table, which every vertex and mesh program now reads root
  views through ("Bring-up diagnostics", `VICTORY_TRACE_ROOT_SPAN`); and one access is one lookup,
  so an access's later dwords past a page boundary are read from the pool, not the title's next page.
- Next run: `VICTORY_DEBUG_PS=id` with the pass trace names the pixel program, so the draws and the
  vertex program, of each shard.

### Loads whose dwords cross a title page (fixed)

A root view of a vertex or mesh program is title memory, one page-table lookup an access, at its
first byte. The view that lookup names is the pool from that page on, but the title maps its next
64 KiB page anywhere in the pool (vertex buffers in descending pool order). So a load whose later
dwords lie on the next title page read them from the wrong memory. The mesh programs read each
vertex's position as two dwords (`buffer_load_dwordx2 ... offen`, x in 24 bits of the first, y and z
in the second) at a stride that need not divide 64 KiB, so about once a page a vertex took a garbage
y and z, and every triangle sharing it became a long shard fanning from one point. Raw buffer loads
of more than one dword through a root view now look up the page of their last dword too, in the
lanes whose access crosses a page, and take each dword after the boundary from that page's own
view (`Lower::title_load_tail`). Test, on the GPU:
`addr_tests::a_vertex_fetch_straddling_title_pages_apart_in_the_pool_reads_each_dword_where_the_title_has_it`
(a triangle whose second vertex's x ends one page and y starts the next, mapped apart in the pool:
the target stayed empty before, covered now; with the pages next to each other in the pool it passed
either way).

The same holds for every other access of more than one dword that can cross a page, and is fixed
the same way: global loads (`global_load_dwordx2..4`), scalar loads from memory (`s_load_dwordx2..16`)
and through root views (`s_buffer_load_*`), typed-format loads (`tbuffer_load_format_*` of 8 bytes or
more), and stores (`global_store_dwordx2..4`, `buffer_store_dwordx2..4` through a root UAV). A loaded
dword on the next page is read through that page's own view (`Lower::tail_pick`). A store writes
each dword once: through the first page's view or the next page's, the other one sent out of bounds
(dropped by its bounds check), so nothing lands in the pool after the first page, which is another
title page or none (`Lower::tail_store`). Accesses that cannot cross keep one lookup: single dwords
and the bytes and halves in one, atomics (aligned to their size, 4 or 8 bytes), and BVH nodes (node
addresses are multiples of 64; a node is read as 64 bytes and the box tail as 48 from the next
64-byte boundary). Tests, on the GPU, each with the two pages apart in the pool and failing before:
`addr_tests::a_{global_load,global_store,scalar_load,scalar_buffer_load,typed_format_load,buffer_store}_straddling_title_pages_apart_in_the_pool_*`.
A compute program that uses no title memory itself keeps host root views (`root_memory`), which run
on linearly in the pool past their first page: a store through one crossing a page writes into the
pool after it. No case is known; not changed.
Whether this was the bunk bed's shards is not proven: two headless runs with the change (28 November,
pass trace at the 9th world present, one with `VICTORY_DEBUG_PS=id`) showed no shards in their
G-buffer, and no "with a gap" view, but each run's camera showed another scene (a character close
up, a garden wall), not the cell.

## Pages shaders miss by address (`VICTORY_TRACE_MISSES=1`)

With `VICTORY_POOL_WINDOWS` a program that computes an address in a window that is not live finds the null view: it reads zeros and its writes are dropped, and nothing said so. `VICTORY_POOL_WINDOWS_LOOK=1` avoids it by making every window with a page in memory live, read or not. To know which windows are really read, `VICTORY_TRACE_MISSES=1` (off by default) translates programs so that such an access sets its page's bit in one bitmap of the 40-bit address space (root UAV `u0` of the memory space; reads and writes apart), and every five seconds logs the windows with pages missed since the last line ("pages shaders missed by address"), and whether each is live by then. Use it with `VICTORY_POOL_WINDOWS_LOOK=0`.

Limits: an access counts by its first byte's page alone; a line does not say when the miss was or whether the value mattered; fragment programs that store lose their early depth test and every translation differs (another cache key), so no speed is measured with it. With it off, a translation is byte for byte what it was.
