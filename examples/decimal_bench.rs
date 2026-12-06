#[path = "support/codec_lab.rs"]
mod codec_lab;
#[path = "support/decimal_values.rs"]
mod decimal_values;

fn main() -> Result<(), String> {
    codec_lab::run(&[codec_lab::Prototype {
        name: "decimal-for",
        encode_values: decimal_values::encode,
        decode_values: decimal_values::decode,
    }])
}
