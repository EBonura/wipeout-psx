//! Establish draw state explicitly when taking the GPU from another game.

const COMMANDS: [u32; 2] = [
    psx_hw::gpu::gp0::tex_window(0, 0, 0, 0),
    psx_hw::gpu::gp0::mask_bit(false, false),
];

pub fn restore() {
    for command in COMMANDS {
        psx_io::gpu::wait_command_ready();
        psx_io::gpu::write_command(command);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_texture_window_then_disables_both_mask_bits() {
        assert_eq!(COMMANDS, [0xe200_0000, 0xe600_0000]);
    }
}
