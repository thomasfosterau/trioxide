//! What `fetch`, still in JavaScript, needs of `native:tcp` that nothing else there does.

use std::{net::SocketAddr, time::Duration};

use trioxide_ecma::{self as js, Call, Completion, Value};

use super::number;

/// `connect_socket(ip, port, connected)`, as [`super::connect`].
pub fn connect_socket(call: &Call<'_>) -> Completion {
    let ip = crate::text(call, 0)?.to_string();
    let port = u16::try_from(crate::size(call, 1, 0)?).unwrap_or_default();
    Ok(super::connect((&ip, port), None, call.argument(2))
        .map_or_else(|failure| failure, Value::from))
}

/// `find_addresses(host, found)`, as [`super::lookup`].
pub fn find_addresses(call: &Call<'_>) -> Completion {
    super::lookup(crate::text(call, 0)?.to_string(), call.argument(1));
    Ok(Value::Undefined)
}

/// `addresses(stream)`: the IP address, port and family of its own side, then of the other side.
pub fn addresses(call: &Call<'_>) -> Completion {
    let stream = number(&call.argument(0));
    let sides = [super::local_address(stream), super::peer_address(stream)];
    Ok(js::create_array_from_list(sides.into_iter().flat_map(parts)).into())
}

fn parts(address: Option<SocketAddr>) -> [Value; 3] {
    address.map_or_else(Default::default, |address| {
        let family = if address.is_ipv4() { "IPv4" } else { "IPv6" };
        let port = u32::from(address.port());
        [address.ip().to_string().into(), port.into(), family.into()]
    })
}

/// `stay_open(stream)`: sends data without delay, and checks for a minute without any whether the
/// other side is still there.
pub fn stay_open(call: &Call<'_>) -> Completion {
    let stream = number(&call.argument(0));
    super::set_no_delay(stream, true);
    super::set_keep_alive(stream, true, Duration::from_secs(60));
    Ok(Value::Undefined)
}
