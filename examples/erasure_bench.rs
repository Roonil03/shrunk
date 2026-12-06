#[path = "support/codec_lab.rs"]
mod codec_lab;
#[path = "support/erasure_values.rs"]
mod erasure_values;

fn main() -> Result<(), String> {
    codec_lab::run(&[
        codec_lab::Prototype {
            name: "xor-window",
            encode_values: erasure_values::encode_plain,
            decode_values: erasure_values::decode,
        },
        codec_lab::Prototype {
            name: "erasure-xor",
            encode_values: erasure_values::encode,
            decode_values: erasure_values::decode,
        },
    ])
}
