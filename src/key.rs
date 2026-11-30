//! Byte-level core of the issue key parser, proved with Verus.
//!
//! `models::Issue::from_key` and `models::from_repo_key` keep `str::trim`, the
//! error text and the `String` copies. This module finds the separators and
//! reads the number. The separators are ASCII, and a UTF-8 continuation byte is
//! never ASCII, so each index that it returns is a char boundary.
//!
//! Proof: `verus --crate-type=lib src/key.rs`.

use vstd::prelude::*;

verus! {

pub const COLON: u8 = 58;
pub const HASH: u8 = 35;
pub const SLASH: u8 = 47;

/// A byte that a forge, an owner or a repo name can hold.
pub open spec fn plain(b: u8) -> bool {
    b != COLON && b != HASH && b != SLASH
}

pub open spec fn is_digit(b: u8) -> bool {
    48 <= b <= 57
}

/// `s` is `forge:owner/name`, with the colon at `c` and the slash at `k`.
/// Each of the three parts is non-empty and holds only plain bytes.
pub open spec fn repo_key_at(s: Seq<u8>, c: int, k: int) -> bool {
    &&& 0 < c && c + 1 < k && k + 1 < s.len()
    &&& s[c] == COLON
    &&& s[k] == SLASH
    &&& forall|j: int| 0 <= j < s.len() && j != c && j != k ==> plain(#[trigger] s[j])
}

/// `s` is `<anything>#<digits>`, with the hash at `h` and at least one digit.
pub open spec fn number_at(s: Seq<u8>, h: int) -> bool {
    &&& 0 <= h && h + 1 < s.len()
    &&& s[h] == HASH
    &&& forall|j: int| h < j < s.len() ==> is_digit(#[trigger] s[j])
}

/// The decimal value of a digit string.
pub open spec fn value(s: Seq<u8>) -> nat
    decreases s.len(),
{
    if s.len() == 0 {
        0
    } else {
        value(s.drop_last()) * 10 + (s.last() - 48) as nat
    }
}

/// The decimal digits of `n`, without leading zeros. This is the spec of
/// `format!("{n}")`. Verus does not see `format!`, so that link is trusted.
pub open spec fn decimal(n: nat) -> Seq<u8>
    decreases n,
{
    if n < 10 {
        seq![(48 + n) as u8]
    } else {
        decimal(n / 10).push((48 + n % 10) as u8)
    }
}

/// The bytes of `Issue::key()` for the parts `forge`, `owner`, `name` and `n`.
pub open spec fn key_bytes(forge: Seq<u8>, owner: Seq<u8>, name: Seq<u8>, n: nat) -> Seq<u8> {
    forge + seq![COLON] + owner + seq![SLASH] + name + seq![HASH] + decimal(n)
}

pub open spec fn part_ok(s: Seq<u8>) -> bool {
    s.len() > 0 && forall|j: int| 0 <= j < s.len() ==> plain(#[trigger] s[j])
}

/// Find the colon and the slash of `forge:owner/name`.
/// `None` exactly when no split satisfies `repo_key_at`.
pub fn split_repo_key(s: &[u8]) -> (r: Option<(usize, usize)>)
    ensures
        r matches Some((c, k)) ==> repo_key_at(s@, c as int, k as int),
        r is None ==> forall|c: int, k: int| !repo_key_at(s@, c, k),
{
    let n = s.len();
    let mut c: usize = 0;
    while c < n && s[c] != COLON
        invariant
            c <= n,
            n == s@.len(),
            forall|j: int| 0 <= j < c ==> plain(#[trigger] s@[j]),
        decreases n - c,
    {
        if s[c] == HASH || s[c] == SLASH {
            assert(forall|c2: int, k2: int| !repo_key_at(s@, c2, k2)) by {
                assert forall|c2: int, k2: int| !repo_key_at(s@, c2, k2) by {
                    if repo_key_at(s@, c2, k2) {
                        if c2 < c {
                            assert(plain(s@[c2]));
                        } else if c2 > c {
                            assert(plain(s@[c as int]));
                        } else {
                        }
                    }
                }
            }
            return None;
        }
        c += 1;
    }
    if c == n || c == 0 {
        assert forall|c2: int, k2: int| !repo_key_at(s@, c2, k2) by {
            if repo_key_at(s@, c2, k2) {
                if c2 < c {
                    assert(plain(s@[c2]));
                }
            }
        }
        return None;
    }
    let mut k: Option<usize> = None;
    let mut i: usize = c + 1;
    while i < n
        invariant
            0 < c < i <= n,
            n == s@.len(),
            s@[c as int] == COLON,
            forall|j: int| 0 <= j < c ==> plain(#[trigger] s@[j]),
            k matches Some(kk) ==> c < kk < i && s@[kk as int] == SLASH,
            forall|j: int| c < j < i && (k matches Some(kk) ==> j != kk) ==> plain(#[trigger] s@[j]),
        decreases n - i,
    {
        let b = s[i];
        if b == COLON || b == HASH || (b == SLASH && k.is_some()) {
            assert forall|c2: int, k2: int| !repo_key_at(s@, c2, k2) by {
                if repo_key_at(s@, c2, k2) {
                    if c2 < c {
                        assert(plain(s@[c2]));
                    } else if c2 > c {
                        assert(plain(s@[c as int]));
                    } else if b == SLASH {
                        let kk = k->Some_0 as int;
                        if k2 != i as int {
                            assert(plain(s@[i as int]));
                        } else {
                            assert(plain(s@[kk]));
                        }
                    } else {
                        assert(plain(s@[i as int]));
                    }
                }
            }
            return None;
        }
        if b == SLASH {
            k = Some(i);
        }
        i += 1;
    }
    match k {
        Some(kk) if c + 1 < kk && kk + 1 < n => Some((c, kk)),
        _ => {
            assert forall|c2: int, k2: int| !repo_key_at(s@, c2, k2) by {
                if repo_key_at(s@, c2, k2) {
                    if c2 < c {
                        assert(plain(s@[c2]));
                    } else if c2 > c {
                        assert(plain(s@[c as int]));
                    } else {
                        match k {
                            Some(kk) => {
                                if k2 != kk as int {
                                    assert(plain(s@[kk as int]));
                                }
                            },
                            None => {
                                assert(plain(s@[k2]));
                            },
                        }
                    }
                }
            }
            None
        },
    }
}

proof fn lemma_value_push(s: Seq<u8>, d: u8)
    ensures
        value(s.push(d)) == value(s) * 10 + (d - 48) as nat,
{
    assert(s.push(d).drop_last() =~= s);
}

proof fn lemma_value_grows(s: Seq<u8>, a: int, j: int, m: int)
    requires
        0 <= a <= j <= m <= s.len(),
        forall|x: int| a <= x < m ==> is_digit(#[trigger] s[x]),
    ensures
        value(s.subrange(a, j)) <= value(s.subrange(a, m)),
    decreases m - j,
{
    if j < m {
        lemma_value_grows(s, a, j, m - 1);
        assert(s.subrange(a, m).drop_last() =~= s.subrange(a, m - 1));
    }
}

/// Find the last hash and read the digits after it.
/// `Some` exactly when a valid hash exists and its digits fit in a `u64`.
#[expect(clippy::manual_range_contains, reason = "Verus has no spec for RangeInclusive::contains or u8::is_ascii_digit")]
pub fn split_number(s: &[u8]) -> (r: Option<(usize, u64)>)
    ensures
        r matches Some((h, v)) ==> number_at(s@, h as int) && v as nat == value(
            s@.subrange(h + 1, s@.len() as int),
        ),
        r is None ==> forall|h: int|
            number_at(s@, h) ==> value(s@.subrange(h + 1, s@.len() as int)) > u64::MAX,
{
    let n = s.len();
    let mut i: usize = n;
    while i > 0 && s[i - 1] != HASH
        invariant
            i <= n,
            n == s@.len(),
            forall|j: int| i <= j < n ==> s@[j] != HASH,
        decreases i,
    {
        i -= 1;
    }
    if i == 0 || i == n {
        assert forall|h: int| !number_at(s@, h) by {
            if number_at(s@, h) && i == n && h + 1 < n {
                assert(is_digit(s@[n - 1]));
            }
        }
        return None;
    }
    let h = i - 1;
    // Any valid hash is this one: a later hash would sit among the digits.
    assert forall|h2: int| #[trigger] number_at(s@, h2) implies h2 == h by {
        if h2 < h {
            assert(is_digit(s@[h as int]));
        }
    }
    let mut j: usize = i;
    let mut acc: u64 = 0;
    while j < n
        invariant
            h + 1 == i <= j <= n,
            n == s@.len(),
            s@[h as int] == HASH,
            forall|x: int| i <= x < j ==> is_digit(#[trigger] s@[x]),
            acc as nat == value(s@.subrange(i as int, j as int)),
            forall|h2: int| #[trigger] number_at(s@, h2) ==> h2 == h,
        decreases n - j,
    {
        let b = s[j];
        if b < 48 || b > 57 {
            assert forall|h2: int| !number_at(s@, h2) by {
                if number_at(s@, h2) {
                    assert(is_digit(s@[j as int]));
                }
            }
            return None;
        }
        proof {
            lemma_value_push(s@.subrange(i as int, j as int), b);
            assert(s@.subrange(i as int, j as int).push(b) =~= s@.subrange(i as int, j + 1));
        }
        let d = (b - 48) as u64;
        if acc > (u64::MAX - d) / 10 {
            assert forall|h2: int| number_at(s@, h2) implies value(
                s@.subrange(h2 + 1, s@.len() as int),
            ) > u64::MAX by {
                assert forall|x: int| i <= x < n implies is_digit(#[trigger] s@[x]) by {
                    assert(number_at(s@, h as int));
                }
                assert(acc * 10 + d > u64::MAX) by (nonlinear_arith)
                    requires
                        acc > (u64::MAX - d) / 10,
                        d <= 9,
                ;
                lemma_value_grows(s@, i as int, j + 1, n as int);
            }
            return None;
        }
        assert(acc * 10 + d <= u64::MAX) by (nonlinear_arith)
            requires
                acc <= (u64::MAX - d) / 10,
                d <= 9,
        ;
        acc = acc * 10 + d;
        j += 1;
    }
    Some((h, acc))
}

proof fn lemma_decimal(n: nat)
    ensures
        decimal(n).len() > 0,
        forall|x: int| 0 <= x < decimal(n).len() ==> is_digit(#[trigger] decimal(n)[x]),
        value(decimal(n)) == n,
    decreases n,
{
    if n < 10 {
        let d = seq![(48 + n) as u8];
        assert(d.drop_last() =~= Seq::<u8>::empty());
        assert(value(d) == value(d.drop_last()) * 10 + (d.last() - 48) as nat);
        assert(value(Seq::<u8>::empty()) == 0);
    } else {
        let d = (48 + n % 10) as u8;
        lemma_decimal(n / 10);
        lemma_value_push(decimal(n / 10), d);
        assert((d - 48) as nat == n % 10);
        assert(n == (n / 10) * 10 + n % 10);
    }
}

/// Round trip: the key of valid parts splits back into the same parts.
pub proof fn lemma_round_trip(forge: Seq<u8>, owner: Seq<u8>, name: Seq<u8>, n: nat)
    requires
        part_ok(forge),
        part_ok(owner),
        part_ok(name),
    ensures
        ({
            let s = key_bytes(forge, owner, name, n);
            let h = (forge.len() + owner.len() + name.len() + 2) as int;
            let c = forge.len() as int;
            let k = (forge.len() + owner.len() + 1) as int;
            &&& number_at(s, h)
            &&& value(s.subrange(h + 1, s.len() as int)) == n
            &&& repo_key_at(s.subrange(0, h), c, k)
            &&& s.subrange(0, c) == forge
            &&& s.subrange(c + 1, h) == owner + seq![SLASH] + name
        }),
{
    let s = key_bytes(forge, owner, name, n);
    let h = (forge.len() + owner.len() + name.len() + 2) as int;
    let c = forge.len() as int;
    let k = (forge.len() + owner.len() + 1) as int;
    lemma_decimal(n);
    assert(s.subrange(h + 1, s.len() as int) =~= decimal(n));
    assert(s.subrange(0, c) =~= forge);
    assert(s.subrange(c + 1, h) =~= owner + seq![SLASH] + name);
    let r = s.subrange(0, h);
    assert forall|j: int| 0 <= j < r.len() && j != c && j != k implies plain(#[trigger] r[j]) by {
        if j < c {
            assert(r[j] == forge[j]);
        } else if j < k {
            assert(r[j] == owner[j - c - 1]);
        } else {
            assert(r[j] == name[j - k - 1]);
        }
    }
    assert forall|j: int| h < j < s.len() implies is_digit(#[trigger] s[j]) by {
        assert(s[j] == decimal(n)[j - h - 1]);
    }
}

/// The two exec functions return the parts of a key built from valid parts.
pub proof fn lemma_round_trip_unique(
    forge: Seq<u8>,
    owner: Seq<u8>,
    name: Seq<u8>,
    n: nat,
    h2: int,
    c2: int,
    k2: int,
)
    requires
        part_ok(forge),
        part_ok(owner),
        part_ok(name),
        number_at(key_bytes(forge, owner, name, n), h2),
        repo_key_at(key_bytes(forge, owner, name, n).subrange(0, h2), c2, k2),
    ensures
        h2 == forge.len() + owner.len() + name.len() + 2,
        c2 == forge.len(),
        k2 == forge.len() + owner.len() + 1,
{
    lemma_round_trip(forge, owner, name, n);
    let s = key_bytes(forge, owner, name, n);
    let h = (forge.len() + owner.len() + name.len() + 2) as int;
    let c = forge.len() as int;
    let k = (forge.len() + owner.len() + 1) as int;
    if h2 < h {
        assert(is_digit(s[h]));
    }
    if h2 > h {
        assert(is_digit(s[h2]));
    }
    let r = s.subrange(0, h);
    if c2 != c {
        if c2 == k {
            assert(r[k] == SLASH);
        } else {
            assert(plain(r[c2]));
        }
    }
    if k2 != k {
        assert(plain(r[k2]));
    }
}

/// End to end on the exec code: the bytes of a valid key parse to its parts.
#[cfg(verus_keep_ghost)]
fn check_round_trip(
    s: &[u8],
    Ghost(forge): Ghost<Seq<u8>>,
    Ghost(owner): Ghost<Seq<u8>>,
    Ghost(name): Ghost<Seq<u8>>,
    number: u64,
)
    requires
        part_ok(forge),
        part_ok(owner),
        part_ok(name),
        s@ == key_bytes(forge, owner, name, number as nat),
{
    proof {
        lemma_round_trip(forge, owner, name, number as nat);
    }
    let (h, v) = match split_number(s) {
        Some(r) => r,
        None => {
            assert(false);
            return;
        },
    };
    let repo = vstd::slice::slice_subrange(s, 0, h);
    let (c, k) = match split_repo_key(repo) {
        Some(r) => r,
        None => {
            assert(false);
            return;
        },
    };
    proof {
        lemma_round_trip_unique(forge, owner, name, number as nat, h as int, c as int, k as int);
    }
    assert(v == number);
    assert(s@.subrange(0, c as int) == forge);
    assert(s@.subrange(c + 1, h as int) == owner + seq![SLASH] + name);
}

} // verus!
