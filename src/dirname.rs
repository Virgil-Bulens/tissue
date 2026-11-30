//! The check that a repository name is safe as one directory name, proved
//! with Verus.
//!
//! `config::Config::checkout` puts an unmapped repository at
//! `<workspace_root>/repos/<name>`. The name comes from a forge, so it is
//! external input. A name that this module accepts is one path component: it
//! holds no slash, and it is not `.` or `..`, so it cannot leave `repos/`.
//!
//! Proof: `verus --crate-type=lib src/dirname.rs`.

use vstd::prelude::*;

verus! {

pub const DOT: u8 = 46;
pub const SLASH: u8 = 47;

/// An ASCII letter or digit, `-`, `.` or `_`.
pub open spec fn name_byte(b: u8) -> bool {
    (48 <= b <= 57) || (65 <= b <= 90) || (97 <= b <= 122) || b == 45 || b == DOT || b == 95
}

/// `s` is a non-empty name of name bytes, other than `.` and `..`.
pub open spec fn dir_name(s: Seq<u8>) -> bool {
    &&& s.len() > 0
    &&& !(s.len() == 1 && s[0] == DOT)
    &&& !(s.len() == 2 && s[0] == DOT && s[1] == DOT)
    &&& forall|j: int| 0 <= j < s.len() ==> name_byte(#[trigger] s[j])
}

/// True exactly when `s` is a `dir_name`. A true result also guarantees that
/// `s` holds no slash.
pub fn is_dir_name(s: &[u8]) -> (r: bool)
    ensures
        r == dir_name(s@),
        r ==> forall|j: int| 0 <= j < s@.len() ==> #[trigger] s@[j] != SLASH,
{
    let n = s.len();
    if n == 0 || (n == 1 && s[0] == DOT) || (n == 2 && s[0] == DOT && s[1] == DOT) {
        return false;
    }
    let mut i: usize = 0;
    while i < n
        invariant
            i <= n,
            n == s@.len(),
            forall|j: int| 0 <= j < i ==> name_byte(#[trigger] s@[j]),
        decreases n - i,
    {
        let b = s[i];
        let ok = matches!(b, 48..=57 | 65..=90 | 97..=122 | 45 | DOT | 95);
        if !ok {
            assert(!name_byte(s@[i as int]));
            return false;
        }
        i += 1;
    }
    assert forall|j: int| 0 <= j < s@.len() implies #[trigger] s@[j] != SLASH by {
        assert(name_byte(s@[j]));
    }
    true
}

} // verus!
