//! Minimal DNS packets for the `sail-track.local` A record.

const HOST: &[u8] = b"sail-track";
const DOMAIN: &[u8] = b"local";

pub fn is_query_for_us(packet: &[u8]) -> bool {
    let Some(question_end) = our_question_end(packet) else {
        return false;
    };
    let qtype = u16::from_be_bytes([packet[question_end], packet[question_end + 1]]);
    let qclass = u16::from_be_bytes([packet[question_end + 2], packet[question_end + 3]]);
    (qtype == 1 || qtype == 255) && (qclass & 0x7fff) == 1
}

/// Writes a unicast-style answer that echoes the first question.
pub fn answer(query: &[u8], ip: [u8; 4], out: &mut [u8]) -> Option<usize> {
    let name_end = our_question_end(query)?;
    let question_end = name_end.checked_add(4)?;
    if question_end > query.len() || question_end > out.len() {
        return None;
    }
    out[..question_end].copy_from_slice(&query[..question_end]);
    out[2] = 0x84;
    out[3] = 0x00;
    out[4] = 0;
    out[5] = 1;
    out[6] = 0;
    out[7] = 1;
    out[8] = 0;
    out[9] = 0;
    out[10] = 0;
    out[11] = 0;
    let after = write_pointer_rr(out, question_end, 0x0c, ip)?;
    Some(after)
}

/// Unsolicited announcement used when the DHCP address changes.
pub fn announce(ip: [u8; 4], out: &mut [u8]) -> Option<usize> {
    if out.len() < 12 {
        return None;
    }
    out[..12].fill(0);
    out[2] = 0x84;
    out[3] = 0x00;
    out[7] = 1;
    let mut i = 12;
    i = write_name(out, i)?;
    write_rr_tail(out, i, ip)
}

fn our_question_end(packet: &[u8]) -> Option<usize> {
    if packet.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    if flags & 0x8000 != 0 {
        return None;
    }
    let questions = u16::from_be_bytes([packet[4], packet[5]]);
    if questions == 0 {
        return None;
    }
    let mut i = 12;
    let mut matched = true;
    for expected in [HOST, DOMAIN] {
        if i >= packet.len() {
            return None;
        }
        let len = packet[i] as usize;
        if len & 0xc0 != 0 || len != expected.len() {
            matched = false;
            break;
        }
        let start = i + 1;
        let end = start + len;
        if end > packet.len() || &packet[start..end] != expected {
            matched = false;
            break;
        }
        i = end;
    }
    if !matched {
        return None;
    }
    if i >= packet.len() || packet[i] != 0 {
        return None;
    }
    let name_end = i + 1;
    if name_end + 4 > packet.len() {
        return None;
    }
    Some(name_end)
}

fn write_name(out: &mut [u8], mut i: usize) -> Option<usize> {
    for label in [HOST, DOMAIN] {
        if i + 1 + label.len() > out.len() {
            return None;
        }
        out[i] = label.len() as u8;
        i += 1;
        out[i..i + label.len()].copy_from_slice(label);
        i += label.len();
    }
    if i >= out.len() {
        return None;
    }
    out[i] = 0;
    Some(i + 1)
}

fn write_pointer_rr(out: &mut [u8], i: usize, name_offset: u8, ip: [u8; 4]) -> Option<usize> {
    if i + 2 > out.len() {
        return None;
    }
    out[i] = 0xc0;
    out[i + 1] = name_offset;
    write_rr_tail(out, i + 2, ip)
}

fn write_rr_tail(out: &mut [u8], i: usize, ip: [u8; 4]) -> Option<usize> {
    // type A, cache-flush class IN, TTL 120, RDLENGTH 4, IPv4
    const TAIL: usize = 10;
    if i + TAIL > out.len() {
        return None;
    }
    out[i..i + TAIL].copy_from_slice(&[0x00, 0x01, 0x80, 0x01, 0x00, 0x00, 0x00, 120, 0x00, 0x04]);
    let ip_at = i + TAIL;
    if ip_at + 4 > out.len() {
        return None;
    }
    out[ip_at..ip_at + 4].copy_from_slice(&ip);
    Some(ip_at + 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query() -> Vec<u8> {
        let mut packet = vec![
            0x12, 0x34, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        packet.push(HOST.len() as u8);
        packet.extend_from_slice(HOST);
        packet.push(DOMAIN.len() as u8);
        packet.extend_from_slice(DOMAIN);
        packet.push(0);
        packet.extend_from_slice(&[0x00, 0x01, 0x00, 0x01]);
        packet
    }

    #[test]
    fn answers_an_a_query_for_sail_track() {
        let query = query();
        assert!(is_query_for_us(&query));
        let mut out = [0u8; 128];
        let n = answer(&query, [192, 168, 43, 20], &mut out).unwrap();
        assert_eq!(&out[0..2], &[0x12, 0x34]);
        assert_eq!(&out[2..4], &[0x84, 0x00]);
        assert_eq!(&out[6..8], &[0x00, 0x01]);
        assert_eq!(&out[n - 4..n], &[192, 168, 43, 20]);
    }

    #[test]
    fn ignores_other_names_and_responses() {
        let mut other = query();
        other[12] = 3;
        assert!(!is_query_for_us(&other));
        let mut response = query();
        response[2] = 0x84;
        assert!(!is_query_for_us(&response));
    }

    #[test]
    fn announcement_carries_the_address() {
        let mut out = [0u8; 64];
        let n = announce([10, 0, 0, 8], &mut out).unwrap();
        assert_eq!(&out[2..4], &[0x84, 0x00]);
        assert_eq!(&out[n - 4..n], &[10, 0, 0, 8]);
        assert!(out[..n].windows(HOST.len()).any(|w| w == HOST));
    }
}
