pub fn varint(buf: &[u8]) -> (i64, usize) {
    let mut value = 0u64;
    let mut length = 0;

    for &byte in buf.iter().take(8) {
        value = (value << 7) | (byte as u64 & 0x7F);
        length += 1;
        if byte & 0x80 == 0 {
            return (value as i64, length);
        }
    }

    value = (value << 8) | (buf[8] as u64);
    length += 1;

    (value as i64, length)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_varint() {
        let data = [0b10000010, 0b00000001];
        let (value, length) = varint(&data);
        assert_eq!(value, 257);
        assert_eq!(length, 2);
    }

    #[test]
    fn test_varint_single_byte() {
        let data = [0b00000010];
        let (value, length) = varint(&data);
        assert_eq!(value, 2);
        assert_eq!(length, 1);
    }

    #[test]
    fn test_varint_eight_bytes() {
        let data = [
            0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001,
            0b00000001,
        ];
        let (value, length) = varint(&data);
        assert_eq!(value, 0x02040810204081);
        assert_eq!(length, 8);
    }

    #[test]
    fn test_varint_nine_bytes() {
        let data = [
            0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001,
            0b10000001, 0b00001111,
        ];
        let (value, length) = varint(&data);
        assert_eq!(value, 0x020408102040810f);
        assert_eq!(length, 9);
    }
}
