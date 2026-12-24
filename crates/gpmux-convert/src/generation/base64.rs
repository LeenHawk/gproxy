//! Inline media is encoded using the standard alphabet. Some clients send
//! unpadded or URL-safe data, and MIME producers can wrap lines.
use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};

const CONFIG: GeneralPurposeConfig =
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent);
const STANDARD: GeneralPurpose = GeneralPurpose::new(&alphabet::STANDARD, CONFIG);
const URL_SAFE: GeneralPurpose = GeneralPurpose::new(&alphabet::URL_SAFE, CONFIG);

pub(super) fn encode(data: &[u8]) -> String {
    STANDARD.encode(data)
}

pub(super) fn decode(text: &str) -> Option<Vec<u8>> {
    let mut data = text.trim_end();
    let joined;
    if data.contains(['\r', '\n']) {
        joined = data.replace(['\r', '\n'], "");
        data = &joined;
    }
    STANDARD
        .decode(data)
        .or_else(|_| URL_SAFE.decode(data))
        .ok()
}
