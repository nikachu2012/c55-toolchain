//! Run-time library sources and headers that are built into the tools, so that nothing has to be installed.
use crate::{ar, asm, cc};
use std::path::Path;

pub static HEADERS: &[(&str, &str)] = &[
    ("assert.h", include_str!("../rt/include/assert.h")),
    ("c55sim.h", include_str!("../rt/include/c55sim.h")),
    ("c55x.h", include_str!("../rt/include/c55x.h")),
    ("ctype.h", include_str!("../rt/include/ctype.h")),
    ("errno.h", include_str!("../rt/include/errno.h")),
    ("float.h", include_str!("../rt/include/float.h")),
    ("gsm.h", include_str!("../rt/include/gsm.h")),
    ("inttypes.h", include_str!("../rt/include/inttypes.h")),
    ("iso646.h", include_str!("../rt/include/iso646.h")),
    ("limits.h", include_str!("../rt/include/limits.h")),
    ("math.h", include_str!("../rt/include/math.h")),
    ("setjmp.h", include_str!("../rt/include/setjmp.h")),
    ("stdarg.h", include_str!("../rt/include/stdarg.h")),
    ("stdbool.h", include_str!("../rt/include/stdbool.h")),
    ("stddef.h", include_str!("../rt/include/stddef.h")),
    ("stdint.h", include_str!("../rt/include/stdint.h")),
    ("stdio.h", include_str!("../rt/include/stdio.h")),
    ("stdlib.h", include_str!("../rt/include/stdlib.h")),
    ("string.h", include_str!("../rt/include/string.h")),
    ("time.h", include_str!("../rt/include/time.h")),
];
pub static SOURCES: &[(&str, &str)] = &[
    ("assert.c", include_str!("../rt/src/assert.c")),
    ("boot.asm", include_str!("../rt/src/boot.asm")),
    ("clock.c", include_str!("../rt/src/clock.c")),
    ("console.c", include_str!("../rt/src/console.c")),
    ("ctype.c", include_str!("../rt/src/ctype.c")),
    ("cycles.asm", include_str!("../rt/src/cycles.asm")),
    ("divli.c", include_str!("../rt/src/divli.c")),
    ("divu.asm", include_str!("../rt/src/divu.asm")),
    ("divul.asm", include_str!("../rt/src/divul.asm")),
    ("exit.c", include_str!("../rt/src/exit.c")),
    ("fmtfloat.c", include_str!("../rt/src/fmtfloat.c")),
    ("format.c", include_str!("../rt/src/format.c")),
    ("format.h", include_str!("../rt/src/format.h")),
    ("fp.c", include_str!("../rt/src/fp.c")),
    ("fpconv.c", include_str!("../rt/src/fpconv.c")),
    ("iprintf.c", include_str!("../rt/src/iprintf.c")),
    ("ll.c", include_str!("../rt/src/ll.c")),
    ("malloc.c", include_str!("../rt/src/malloc.c")),
    ("math.c", include_str!("../rt/src/math.c")),
    ("printf.c", include_str!("../rt/src/printf.c")),
    ("semihost.asm", include_str!("../rt/src/semihost.asm")),
    ("setjmp.asm", include_str!("../rt/src/setjmp.asm")),
    ("sprintf.c", include_str!("../rt/src/sprintf.c")),
    ("sqrt.c", include_str!("../rt/src/sqrt.c")),
    ("sscanf.c", include_str!("../rt/src/sscanf.c")),
    ("start.c", include_str!("../rt/src/start.c")),
    ("stdio.c", include_str!("../rt/src/stdio.c")),
    ("stdlib.c", include_str!("../rt/src/stdlib.c")),
    ("string.c", include_str!("../rt/src/string.c")),
    ("strtod.c", include_str!("../rt/src/strtod.c")),
    ("sysmem.asm", include_str!("../rt/src/sysmem.asm")),
    ("vectors.asm", include_str!("../rt/src/vectors.asm")),
];
pub static COMMANDS: &[(&str, &str)] = &[
    ("c5509a.cmd", include_str!("../rt/cmd/c5509a.cmd")),
    ("c5510.cmd", include_str!("../rt/cmd/c5510.cmd")),
    ("c5515.cmd", include_str!("../rt/cmd/c5515.cmd")),
    ("sim.cmd", include_str!("../rt/cmd/sim.cmd")),
];

pub const NAME: &str = "rts55oss.lib";

/// Compile the library and return it as an archive.
pub fn library() -> Result<Vec<u8>, String> {
    let mut m = vec![];
    for (name, text) in SOURCES {
        let stem = Path::new(name).file_stem().unwrap().to_string_lossy();
        let text = match Path::new(name).extension().and_then(|e| e.to_str()) {
            Some("c") => {
                let o = cc::Options { builtin: ALL.get_or_init(all), function_sections: true, ..Default::default() };
                cc::compile(&format!("rt/{name}"), text, &o).map_err(|e| e.join("\n"))?.text
            }
            Some("asm") => text.to_string(),
            _ => continue,
        };
        let r = asm::assemble_str(&format!("rt/{stem}.asm"), &text, asm::Options::default()).map_err(|e| e.join("\n"))?;
        m.push(ar::Member { name: format!("{stem}.obj"), data: r.object.write() });
    }
    Ok(ar::write(&m))
}

static ALL: std::sync::OnceLock<Vec<(&'static str, &'static str)>> = std::sync::OnceLock::new();

/// Public headers and the private ones of the library.
fn all() -> Vec<(&'static str, &'static str)> {
    HEADERS.iter().chain(SOURCES.iter().filter(|s| s.0.ends_with(".h"))).copied().collect()
}
