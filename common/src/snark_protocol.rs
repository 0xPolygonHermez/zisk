/// The protocol of a final SNARK proof. A SNARK proving key is set up for one
/// (`setup-snark`), so choosing it checks the key rather than changing the proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnarkProtocol {
    /// pilfflonk, of a `provingKey/`: the only final SNARK since 1.5.0, which retired PLONK.
    Pilfflonk,
}

impl SnarkProtocol {
    /// The protocol's name in messages.
    pub fn name(self) -> &'static str {
        match self {
            SnarkProtocol::Pilfflonk => "pilfflonk",
        }
    }
}
