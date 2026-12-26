//! Who owns a folder. git refuses to work in a repository that belongs to somebody else.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;

type Handle = *mut c_void;
type Sid = *mut c_void;

const FILE_OBJECT: u32 = 1;
const OWNER: u32 = 1;
const TOKEN_QUERY: u32 = 8;
const TOKEN_USER: u32 = 1;
const ADMINISTRATORS: u32 = 26;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn GetNamedSecurityInfoW(
        name: *const u16,
        kind: u32,
        wanted: u32,
        owner: *mut Sid,
        group: *mut Sid,
        access: *mut *mut c_void,
        audit: *mut *mut c_void,
        descriptor: *mut *mut c_void,
    ) -> u32;
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    fn GetTokenInformation(
        token: Handle,
        class: u32,
        into: *mut c_void,
        length: u32,
        needed: *mut u32,
    ) -> i32;
    fn EqualSid(one: Sid, other: Sid) -> i32;
    fn IsWellKnownSid(sid: Sid, kind: u32) -> i32;
    fn CheckTokenMembership(token: Handle, sid: Sid, is_member: *mut i32) -> i32;
}

unsafe extern "system" {
    fn GetCurrentProcess() -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}

/// Whether this user owns the path, or is an administrator and the administrators own it.
/// Anything that cannot be found out is `false`.
pub fn owned(path: &Path) -> bool {
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: every handle and buffer is checked before it is used and freed after it. The
    // owner points into the descriptor, which lives until the end. The buffer for the user
    // is aligned for the pointer at its start and larger than the largest answer.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut user = [0u64; 32];
        let size = std::mem::size_of_val(&user) as u32;
        let known =
            GetTokenInformation(token, TOKEN_USER, user.as_mut_ptr().cast(), size, &mut 0) != 0;
        CloseHandle(token);
        if !known {
            return false;
        }
        let me: Sid = *user.as_ptr().cast::<Sid>();
        let (mut owner, mut descriptor) = (null_mut(), null_mut());
        let failed = GetNamedSecurityInfoW(
            name.as_ptr(),
            FILE_OBJECT,
            OWNER,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if failed != 0 || owner.is_null() {
            return false;
        }
        let mut member = 0;
        let mine = EqualSid(owner, me) != 0
            || IsWellKnownSid(owner, ADMINISTRATORS) != 0
                && CheckTokenMembership(null_mut(), owner, &mut member) != 0
                && member != 0;
        LocalFree(descriptor);
        mine
    }
}
