//! CONE.C / PAL8005b038: one deformation per completed race callback.
//! Rendering reads the cached offsets and never draws from the BIOS stream.
use crate::{fx::Rng, ship::{Ship, SHIPS}};

pub struct Exhaust {
    valid: [u8; SHIPS],
    offsets: [[[i16; 3]; 3]; SHIPS],
}
impl Exhaust {
    pub const fn new() -> Self { Self { valid: [0; SHIPS], offsets: [[[0;3];3];SHIPS] } }
    pub fn configure(&mut self, ships: &[Ship; SHIPS], common: &wo_format::Common) {
        for (i, ship) in ships.iter().enumerate() {
            let m = wo_format::model::SHIPS + crate::race::model_of(ship.pilot);
            let base = common.bank.vertices_of(&common.parts(m)[0]);
            self.valid[i] = common.models[m].plume.iter().enumerate().fold(0, |bits,(j,&p)|
                bits | if p != wo_format::NO_PLUME && (p as usize) < base.len() { 1 << j } else { 0 });
        }
    }
    #[inline(never)]
    pub fn step(&mut self, ships: &[Ship; SHIPS], own: usize, second: Option<usize>, rng: &mut Rng) {
        for (i, ship) in ships.iter().enumerate() {
            // Native loads thrust as signed short and speed as unsigned short.
            // Local split-screen applies the own-ship rule to both humans.
            let disp = if i == own || second == Some(i) {
                ((ship.thrust_mag as i16 as i32) >> 4) + ((ship.speed as u16 as i32) >> 8)
            } else { 150 };
            for j in 0..3 {
                if self.valid[i] & (1 << j) == 0 { continue; }
                let z = ((rng.next() as i32 - 16383) >> 9) - disp;
                let x = (rng.next() as i32 - 16383) >> 11;
                let y = (rng.next() as i32 - 16383) >> 11;
                self.offsets[i][j] = [x as i16,y as i16,z as i16];
            }
        }
    }
    pub fn vertex(&self, ship: usize, tip: usize, base: wo_format::Vertex) -> wo_format::Vertex {
        let d = self.offsets[ship][tip];
        wo_format::Vertex { x: base.x.wrapping_add(d[0]), y: base.y.wrapping_add(d[1]), z: base.z.wrapping_add(d[2]), ..base }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_tip_order_signed_units_wrap_and_render_reads() {
        let mut ships = core::array::from_fn(|i|Ship::new(i as u8,i == 0));
        ships[0].thrust_mag = -17;
        ships[0].speed = 0xffff;
        let mut owner = Exhaust::new();
        owner.valid[0] = 0b101;
        owner.valid[1] = 0b010;
        let mut rng = Rng::new(1);
        owner.step(&ships,0,None,&mut rng);
        // BIOS(seed1) first nine high15 returns, independently enumerated.
        let draws = [16838,5758,10113,17515,31051,5627,23010,7419,16212];
        let expected = |a:usize,disp:i32|[(draws[a+1]-16383)>>11,
            (draws[a+2]-16383)>>11,((draws[a]-16383)>>9)-disp];
        assert_eq!(owner.offsets[0][0],expected(0,253).map(|v|v as i16));
        assert_eq!(owner.offsets[0][2],expected(3,253).map(|v|v as i16));
        assert_eq!(owner.offsets[1][1],expected(6,150).map(|v|v as i16));
        assert_eq!(owner.offsets[0][1],[0;3]);
        let base = wo_format::Vertex{x:i16::MIN,y:i16::MAX,z:i16::MIN,_pad:123};
        let tip = owner.vertex(0,0,base);
        assert_eq!(tip.x,base.x.wrapping_add(-6));
        assert_eq!(tip.y,base.y.wrapping_add(-4));
        assert_eq!(tip.z,base.z.wrapping_add(-253));
        assert_eq!(tip._pad,123);
        for _ in 0..100 { assert_eq!(owner.vertex(0,0,base),tip); }
        assert_eq!(rng.next(),4086); // Drawing never consumes the stream.
        let mut split_rng = Rng::new(1);
        ships[1].thrust_mag=32; ships[1].speed=256;
        owner.step(&ships,0,Some(1),&mut split_rng);
        assert_eq!(owner.offsets[1][1],expected(6,3).map(|v|v as i16));
    }
}
