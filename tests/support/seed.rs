//! Preserve the original MT19937 fixture and benchmark ordering.
use rand_mt::Mt;

pub struct Seed(pub(super) Mt);

impl Seed {
    pub fn new(seed: u32) -> Self {
        Self(Mt::new_with_key([seed]))
    }

    pub fn below(&mut self, exclusive: usize) -> usize {
        let bits = exclusive.ilog2() + 1;
        loop {
            let value = (self.0.next_u32() >> (32 - bits)) as usize;
            if value < exclusive {
                return value;
            }
        }
    }
}
