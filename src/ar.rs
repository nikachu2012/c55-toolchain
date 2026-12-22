//! Archives (`!<arch>` format, as written by the TI and Unix archivers).
#[derive(Clone, Debug)]
pub struct Member {
    pub name: String,
    pub data: Vec<u8>,
}

pub fn is_archive(b: &[u8]) -> bool {
    b.starts_with(b"!<arch>\n")
}

pub fn parse(b: &[u8]) -> Result<Vec<Member>, String> {
    if !is_archive(b) {
        return Err("not an archive".into());
    }
    let mut i = 8;
    let mut out = vec![];
    let mut names: Vec<u8> = vec![];
    while i + 60 <= b.len() {
        let h = &b[i..i + 60];
        if &h[58..60] != b"`\n" {
            return Err("corrupt archive header".into());
        }
        let text = |r: std::ops::Range<usize>| String::from_utf8_lossy(&h[r]).trim_end().to_string();
        let size: usize = text(48..58).trim().parse().map_err(|_| "corrupt archive size")?;
        let d = b.get(i + 60..i + 60 + size).ok_or("truncated archive")?;
        let n = text(0..16);
        i += 60 + size + (size & 1);
        if n == "//" {
            names = d.to_vec();
        } else if n == "/" || n == "__.SYMDEF" {
            // symbol index: rebuilt on demand
        } else {
            let name = match n.strip_prefix('/').and_then(|o| o.parse::<usize>().ok()) {
                Some(o) => {
                    let t = names.get(o..).unwrap_or(&[]);
                    let e = t.iter().position(|c| matches!(c, b'\n' | 0)).unwrap_or(t.len());
                    String::from_utf8_lossy(&t[..e]).trim_end_matches('/').to_string()
                }
                None => n.trim_end_matches('/').to_string(),
            };
            out.push(Member { name, data: d.to_vec() });
        }
    }
    Ok(out)
}

pub fn write(m: &[Member]) -> Vec<u8> {
    let mut out = b"!<arch>\n".to_vec();
    let mut put = |name: &str, d: &[u8]| {
        out.extend_from_slice(format!("{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", name, 0, 0, 0, "100644", d.len()).as_bytes());
        out.extend_from_slice(d);
        if d.len() & 1 == 1 {
            out.push(b'\n');
        }
    };
    let mut long = vec![];
    let mut heads = vec![];
    for x in m {
        if x.name.len() > 15 || x.name.contains(' ') {
            heads.push(format!("/{}", long.len()));
            long.extend_from_slice(x.name.as_bytes());
            long.extend_from_slice(b"/\n");
        } else {
            heads.push(format!("{}/", x.name));
        }
    }
    if !long.is_empty() {
        put("//", &long);
    }
    for (x, h) in m.iter().zip(heads) {
        put(&h, &x.data);
    }
    out
}
