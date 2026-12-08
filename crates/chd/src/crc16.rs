//! The CRC-16 a version 5 CHD records for each hunk and for its map: CCITT's polynomial 0x1021, from 0xffff, neither
//! reflected nor inverted (CRC-16/IBM-3740, also called CCITT-FALSE), as MAME's `crc16_creator` computes it.

const TABLE: [u16; 256] = {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = (i as u16) << 8;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

/// A CRC-16 being computed.
#[derive(Debug, Clone, Copy)]
pub struct Crc16(u16);

impl Crc16 {
    /// A CRC with nothing added yet.
    pub fn new() -> Crc16 {
        Crc16(0xffff)
    }

    /// Adds `bytes`.
    pub fn update(&mut self, bytes: &[u8]) {
        let mut crc = self.0;
        for &b in bytes {
            crc = (crc << 8) ^ TABLE[usize::from((crc >> 8) as u8 ^ b)];
        }
        self.0 = crc;
    }

    /// The CRC of every byte added.
    pub fn finish(self) -> u16 {
        self.0
    }
}

/// The CRC-16 of `bytes`.
pub fn checksum(bytes: &[u8]) -> u16 {
    let mut crc = Crc16::new();
    crc.update(bytes);
    crc.finish()
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_is_crc_16_ibm_3740() {
        // The catalogue's check value: the CRC of the ASCII digits 1 to 9.
        assert_eq!(super::checksum(b"123456789"), 0x29b1);
    }
}
