//! Says whether the person's `no_proxy` leaves a host out, by the rules that
//! curl follows.

use std::net::{Ipv4Addr, Ipv6Addr};

/// Reports whether curl contacts `host`, the host of a URL such as
/// `example.com` or `[::1]`, without a proxy, because `list`, the value of
/// `no_proxy` or `NO_PROXY`, names it. `list` is `*`, which names every
/// host, or names as [`names`] reads them. A name matches the host and
/// every host below it, whatever its case and a leading or trailing dot.
/// An IP address written without brackets matches the same address, and an
/// address with `/<bits>` matches every address whose first bits are the
/// same.
pub(super) fn excluded(host: &str, list: &str) -> bool {
    if list == "*" {
        return true;
    }
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let host = host.strip_suffix('.').unwrap_or(host);
    let mut tokens = names(list).into_iter();
    if let Ok(address) = host.parse::<Ipv4Addr>() {
        return tokens
            .filter_map(|token| network::<Ipv4Addr>(token, 32))
            .any(|(network, bits)| {
                same_prefix(address.to_bits().into(), network.to_bits().into(), bits, 32)
            });
    }
    if let Ok(address) = host.parse::<Ipv6Addr>() {
        return tokens
            .filter_map(|token| network::<Ipv6Addr>(token, 128))
            .any(|(network, bits)| same_prefix(address.to_bits(), network.to_bits(), bits, 128));
    }
    tokens.any(|token| {
        let token = token.strip_prefix('.').unwrap_or(token);
        let token = token.strip_suffix('.').unwrap_or(token);
        !token.is_empty()
            && (host.eq_ignore_ascii_case(token)
                || host.len() > token.len()
                    && host
                        .get(host.len() - token.len() - 1..)
                        .and_then(|tail| tail.strip_prefix('.'))
                        .is_some_and(|tail| tail.eq_ignore_ascii_case(token)))
    })
}

/// Returns the names of `list` as curl 8 reads them: a name ends at a
/// comma, a space or a tab, spaces and tabs around a name are skipped, and
/// one comma or more separates it from the next. The first name that a
/// comma does not follow is the last that curl reads, so in `a.invalid
/// b.invalid` curl reads only `a.invalid`. A line break is a part of a name.
fn names(list: &str) -> Vec<&str> {
    let blank = |c: char| c == ' ' || c == '\t';
    let mut names = Vec::new();
    let mut rest = list;
    loop {
        rest = rest.trim_start_matches(blank);
        let end = rest
            .find(|c: char| blank(c) || c == ',')
            .unwrap_or(rest.len());
        let (name, after) = rest.split_at(end);
        if !name.is_empty() {
            names.push(name);
        }
        rest = after.trim_start_matches(blank);
        if !rest.starts_with(',') {
            return names;
        }
        rest = rest.trim_start_matches(',');
    }
}

/// Returns the address of `token`, such as `10.0.0.0/8` or `::1`, and
/// the number of its bits that a host must share, which is `most` when the
/// token names no bits, or `None` when `token` is not such an address.
fn network<A: std::str::FromStr>(token: &str, most: u32) -> Option<(A, u32)> {
    let (address, bits) = match token.split_once('/') {
        Some((address, bits)) => (address, bits.parse().ok()?),
        None => (token, most),
    };
    let bits = if bits == 0 { most } else { bits };
    (bits <= most).then_some(())?;
    Some((address.parse().ok()?, bits))
}

/// Reports whether the first `bits` of `width` bits of `a` and `b` are the
/// same.
fn same_prefix(a: u128, b: u128, bits: u32, width: u32) -> bool {
    let shift = width - bits;
    a.checked_shr(shift).unwrap_or(0) == b.checked_shr(shift).unwrap_or(0)
}
