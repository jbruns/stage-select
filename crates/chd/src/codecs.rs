//! The codecs that expand a compressed hunk: chd-rs's, chosen by the header's tags.

use chd::codecs::{
    AVHuffCodec, CdFlacCodec, CdLzmaCodec, CdZlibCodec, CdZstdCodec, CodecImplementation,
    CompressionCodec, HuffmanCodec, LzmaCodec, RawFlacCodec, ZlibCodec, ZstdCodec,
};

use crate::Failure;

/// One codec, ready to expand a hunk.
pub struct Codec {
    name: String,
    inner: Box<dyn CompressionCodec>,
}

/// A codec's name as a header records it: a version 5 tag's four letters, or a version 4 number's meaning.
pub fn name(tag: u32, version: u32) -> String {
    match version {
        4 => match tag {
            0 => "none".into(),
            1 => "zlib".into(),
            2 => "zlib+".into(),
            3 => "A/V Huffman".into(),
            other => format!("number {other}"),
        },
        _ => match tag.to_be_bytes() {
            bytes if bytes.iter().all(u8::is_ascii_graphic) => {
                String::from_utf8_lossy(&bytes).into_owned()
            }
            _ => format!("{tag:#010x}"),
        },
    }
}

/// Makes a codec for hunks of the given size.
type Make = fn(u32) -> chd::Result<Box<dyn CompressionCodec>>;

/// Makes a codec of chd-rs's type `C` for hunks of `hunk_bytes`.
fn make<C: CompressionCodec + CodecImplementation + 'static>(
    hunk_bytes: u32,
) -> chd::Result<Box<dyn CompressionCodec>> {
    Ok(Box::new(C::new(hunk_bytes)?))
}

/// What makes the codec a header of `version` names by `tag`: none for no codec, a tag of 0.
fn maker(tag: u32, version: u32) -> Result<Option<Make>, Failure> {
    if tag == 0 {
        return Ok(None);
    }
    let make: Make = match (version, &tag.to_be_bytes()) {
        (4, _) => match tag {
            1 | 2 => make::<ZlibCodec>,
            3 => make::<AVHuffCodec>,
            _ => return Err(unknown(&name(tag, version))),
        },
        (_, b"zlib") => make::<ZlibCodec>,
        (_, b"lzma") => make::<LzmaCodec>,
        (_, b"huff") => make::<HuffmanCodec>,
        (_, b"flac") => make::<RawFlacCodec>,
        (_, b"zstd") => make::<ZstdCodec>,
        (_, b"cdzl") => make::<CdZlibCodec>,
        (_, b"cdlz") => make::<CdLzmaCodec>,
        (_, b"cdfl") => make::<CdFlacCodec>,
        (_, b"cdzs") => make::<CdZstdCodec>,
        (_, b"avhu") => make::<AVHuffCodec>,
        _ => return Err(unknown(&name(tag, version))),
    };
    Ok(Some(make))
}

/// Refuses the codec `tag` a header of `version` names if this reader doesn't know it, making nothing.
pub fn refuse_unknown(tag: u32, version: u32) -> Result<(), Failure> {
    maker(tag, version).map(drop)
}

impl Codec {
    /// The codec a header of `version` names by `tag`, for hunks of `hunk_bytes`: none for no codec, a tag of 0.
    pub fn new(tag: u32, version: u32, hunk_bytes: u32) -> Result<Option<Codec>, Failure> {
        let Some(make) = maker(tag, version)? else {
            return Ok(None);
        };
        let name = name(tag, version);
        match make(hunk_bytes) {
            Ok(inner) => Ok(Some(Codec { name, inner })),
            Err(e) => Err(Failure::Damaged(format!(
                "its {name} codec can't take its hunks of {hunk_bytes} bytes: {e}"
            ))),
        }
    }

    /// Expands `stored`, hunk `hunk`'s compressed bytes, into `out`. A codec that fails, or panics on what it is given,
    /// says the hunk is damaged; one that panicked is not used again.
    pub fn expand(&mut self, hunk: u64, stored: &[u8], out: &mut [u8]) -> Result<(), Failure> {
        let inner = &mut self.inner;
        let expanded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            inner.decompress(stored, out)
        }));
        match expanded {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(Failure::Damaged(format!(
                "hunk {hunk} can't be expanded with its {} codec: {e}",
                self.name
            ))),
            Err(_) => Err(Failure::Damaged(format!(
                "hunk {hunk} can't be expanded with its {} codec, which failed on what it holds",
                self.name
            ))),
        }
    }
}

/// Why a CHD whose header names codec `name`, which this reader doesn't know, isn't read: never guessed at.
fn unknown(name: &str) -> Failure {
    Failure::Unsupported(format!(
        "it is compressed with a codec Stage Select doesn't read ({name})"
    ))
}
