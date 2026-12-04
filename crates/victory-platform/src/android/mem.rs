//! Bionic memory operations used by the x86-64 PE image mapper.
use std::{io, ptr};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Protect(i32);

impl Protect {
    pub const READ: Self = Self(libc::PROT_READ);
    pub const READ_WRITE: Self = Self(libc::PROT_READ | libc::PROT_WRITE);
    pub const READ_EXECUTE: Self = Self(libc::PROT_READ | libc::PROT_EXEC);
    pub const READ_WRITE_EXECUTE: Self = Self(libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC);
}

pub fn page_size() -> usize {
    // SAFETY: _SC_PAGESIZE is supported by Bionic on every Android ABI.
    unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize }
}

/// # Safety
/// The caller owns the returned mapping and must eventually release it.
pub unsafe fn alloc(at: Option<usize>, len: usize, prot: Protect) -> io::Result<*mut u8> {
    let hint = at.map_or(ptr::null_mut(), |addr| addr as *mut libc::c_void);
    // SAFETY: a fresh private mapping. Using a hint cannot displace another mapping.
    let addr = unsafe {
        libc::mmap(
            hint,
            len,
            prot.0,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if addr == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    if at.is_some() && addr != hint {
        // SAFETY: mmap just returned this entire range to us.
        unsafe { release(addr.cast(), len)? };
        return Err(io::Error::from(io::ErrorKind::AddrInUse));
    }
    Ok(addr.cast())
}

/// # Safety
/// The caller owns this page-aligned range and all accesses to it.
pub unsafe fn protect(addr: *mut u8, len: usize, prot: Protect) -> io::Result<()> {
    // SAFETY: guaranteed by the caller.
    if unsafe { libc::mprotect(addr.cast(), len, prot.0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// # Safety
/// The range must belong to the caller and remain mapped throughout.
pub unsafe fn flush_icache(addr: *mut u8, len: usize) {
    #[cfg(target_arch = "aarch64")]
    {
        unsafe extern "C" {
            fn __clear_cache(start: *mut u8, end: *mut u8);
        }
        // SAFETY: the caller supplies a mapped range.
        unsafe { __clear_cache(addr, addr.add(len)) };
    }
    // Instruction and data caches are coherent on x86-64.
    #[cfg(not(target_arch = "aarch64"))]
    let _ = (addr, len);
}

/// # Safety
/// No references into the mapping may survive this call.
pub unsafe fn release(addr: *mut u8, len: usize) -> io::Result<()> {
    // SAFETY: guaranteed by the caller.
    if unsafe { libc::munmap(addr.cast(), len) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
