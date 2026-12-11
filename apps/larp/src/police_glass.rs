//! Temporary opt-in control for tracing rear-glass transmission.
//! Remove this diagnostic once the stock-tint discrepancy is understood.

use std::sync::atomic::{AtomicBool, Ordering};

const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const SWITCH: &str = "LARP_LIGHT_POLICE_GLASS";
const TINT_COPY_CALL: usize = 0x0377_c6c0;
const STOCK_CALL: [u8; 5] = [0xe8, 0xdb, 0xd6, 0x89, 0xfc];
const MODEL: u64 = 0x006f_b871_5d52_8cae;
const LIVERY: u32 = 0xd5b0_c1fb;
const REAR_TINT: u32 = 0x004a_4a4a;
const FRONT_TINT: u32 = 0x0010_1010;
const PART_LIST_FROM_OUT: usize = 0x2c;
const TAGGED_ENTITY: usize = 0x08;
const ENTITY_MODEL_INFO: usize = 0x20;
const MODEL_ID: usize = 0x60;
const LIST_LIVERY: usize = 0x2e0;

fn requested(value: Option<&str>) -> bool {
    value.is_some_and(|value| value.trim() == "1")
}

/// Install the opt-in control before starting the title.
///
/// # Safety
/// `base` is the mapped image whose original hash is `blake3_hex`; the title
/// cannot execute any part of that image while the call site is patched.
pub(crate) unsafe fn install(blake3_hex: &str, base: usize) {
    if !requested(std::env::var(SWITCH).ok().as_deref()) {
        return;
    }
    if blake3_hex != BUILD {
        tracing::warn!("{SWITCH}: original title build mismatch; keeping stock tint");
        return;
    }
    // The caller already supplies the colour in ECX and the output in RDX.
    // Pack the window index from R13D into RCX's high half. A tail jump uses
    // the original call's return address, home space and stack alignment.
    let mut stub = vec![
        0x4c, 0x89, 0xe8, // mov rax, r13
        0x48, 0xc1, 0xe0, 0x20, // shl rax, 32
        0x89, 0xc9, // mov ecx, ecx
        0x48, 0x09, 0xc1, // or rcx, rax
        0xff, 0x25, 0, 0, 0, 0, // jmp [rip]
    ];
    stub.extend((copy_tint as *const () as u64).to_le_bytes());
    // SAFETY: the caller provides the original image and exclusive startup
    // access; call_stub verifies STOCK_CALL before writing the detour.
    match unsafe { larp_loader::call_stub(base + TINT_COPY_CALL, &STOCK_CALL, &stub) } {
        Ok(()) => tracing::info!("{SWITCH}: opt-in marked-car rear-glass diagnostic enabled"),
        Err(err) => tracing::warn!("{SWITCH}: {err}; keeping stock tint"),
    }
}

/// The original helper writes ECX to the DWORD at RDX. The caller later
/// publishes it to the selected window slot. Preserve that write on all paths.
unsafe extern "win64" fn copy_tint(packed: u64, out: *mut u32) {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    let colour = packed as u32;
    let window = (packed >> 32) as u32;
    let mut tint = colour;
    if matches!(window, 2 | 3) && colour == REAR_TINT {
        // SAFETY: this exact caller supplies an aligned DWORD in its stack
        // frame. The saved parts-list pointer is valid for this call. On the
        // matched livery, the entity and its model info must remain readable
        // through the synchronous copy.
        let matches_car = unsafe {
            let list = out
                .cast::<u8>()
                .add(PART_LIST_FROM_OUT)
                .cast::<usize>()
                .read_unaligned();
            if list == 0 || ((list + LIST_LIVERY) as *const u32).read_unaligned() != LIVERY {
                false
            } else {
                let entity = ((list + TAGGED_ENTITY) as *const usize).read_unaligned() & !0xf;
                let info = if entity == 0 {
                    0
                } else {
                    ((entity + ENTITY_MODEL_INFO) as *const usize).read_unaligned()
                };
                info != 0 && ((info + MODEL_ID) as *const u64).read_unaligned() == MODEL
            }
        };
        if matches_car {
            tint = FRONT_TINT;
            if !LOGGED.swap(true, Ordering::Relaxed) {
                tracing::info!("{SWITCH}: first rear window {window}, {colour:08x} -> {tint:08x}");
            }
        }
    }
    // SAFETY: the original caller provides a writable DWORD.
    unsafe { out.write(tint) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workaround_is_opt_in() {
        assert!(!requested(None));
        for value in ["", "0", "true"] {
            assert!(!requested(Some(value)));
        }
        assert!(requested(Some("1")));
    }

    #[test]
    fn alters_only_the_matched_rear_tint_and_preserves_the_output_write() {
        #[repr(align(16))]
        struct Entity([usize; 5]);
        let mut info = [0_u64; 13];
        let mut entity = Entity([0; 5]);
        let mut list = [0_usize; (LIST_LIVERY + 8) / 8];
        let mut frame = [0_u32; 13];
        entity.0[ENTITY_MODEL_INFO / 8] = info.as_ptr() as usize;
        let mut copy = |window: u32, colour: u32, model: u64, livery: u32, has_list: bool| {
            info[MODEL_ID / 8] = model;
            // A nonmatching livery must be rejected before following its entity.
            list[TAGGED_ENTITY / 8] = if livery == LIVERY {
                entity.0.as_ptr() as usize | 0xb
            } else {
                usize::MAX
            };
            list[LIST_LIVERY / 8] = livery as usize;
            frame[0] = u32::MAX;
            let out = frame.as_mut_ptr();
            // SAFETY: the test supplies the complete stack slot and pointer chain.
            unsafe {
                out.cast::<u8>()
                    .add(PART_LIST_FROM_OUT)
                    .cast::<usize>()
                    .write_unaligned(if has_list { list.as_ptr() as usize } else { 0 });
                copy_tint(u64::from(window) << 32 | u64::from(colour), out);
            }
            frame[0]
        };
        for window in [2, 3] {
            assert_eq!(copy(window, REAR_TINT, MODEL, LIVERY, true), FRONT_TINT);
        }
        for window in [0, 1, 4] {
            assert_eq!(copy(window, REAR_TINT, MODEL, LIVERY, true), REAR_TINT);
        }
        assert_eq!(copy(3, 0x0032_3232, MODEL, LIVERY, true), 0x0032_3232);
        assert_eq!(copy(3, REAR_TINT, MODEL ^ 1, LIVERY, true), REAR_TINT);
        assert_eq!(copy(3, REAR_TINT, MODEL, LIVERY ^ 1, true), REAR_TINT);
        assert_eq!(copy(3, REAR_TINT, MODEL, LIVERY, false), REAR_TINT);
    }
}
