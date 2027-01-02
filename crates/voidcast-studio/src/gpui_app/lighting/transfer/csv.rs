//! Patch sheets are one-way operator references. Include exact desk numbers,
//! never learned values, device IPs, project names or arbitrary user strings.
use super::*;
use std::fmt::Write as _;

fn quoted(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn response(target: DmxTarget, english: bool) -> &'static str {
    match target {
        DmxTarget::ColumnTrigger(_) | DmxTarget::ClipTrigger(_, _) => {
            crate::msg::get(english, desk::DMX_CSV_EDGE)
        }
        DmxTarget::ClipSpeed => "0.1–4×",
        DmxTarget::FxParameter(_) => crate::msg::get(english, desk::DMX_CSV_SCALED),
        _ => "0–100%",
    }
}

pub(super) fn sheet(rows: &[DmxPatch], english: bool) -> String {
    let tr = |t| crate::msg::get(english, t);
    let headings = [
        tr(desk::DMX_CSV_MAP),
        "Universe",
        tr(desk::DMX_START),
        tr(desk::DMX_CSV_END),
        tr(desk::DMX_WIDTH),
        "DMX CH",
        tr(desk::DMX_ATTRIBUTE),
        tr(desk::DMX_CSV_ROLE),
        "bit",
        tr(desk::DMX_CSV_MIN),
        tr(desk::DMX_CSV_MAX),
        tr(desk::DMX_CSV_TARGET),
        tr(desk::DMX_CSV_RANGE),
    ];
    // UTF-8 BOM and CRLF let the native Windows spreadsheet application
    // distinguish Chinese text without relying on the machine codepage.
    let mut out = format!("\u{feff}{}\r\n", headings.map(quoted).join(","));
    for (idx, &patch) in rows.iter().enumerate() {
        let b = patch.binding;
        let target = quoted(&panel::target_name(b.target, english));
        let range = quoted(response(b.target, english));
        let (bits, maximum) = if patch.fine { (16, 65535) } else { (8, 255) };
        for byte in 0..=u16::from(patch.fine) {
            let role = quoted(tr(match (patch.fine, byte) {
                (false, _) => desk::DMX_CSV_SINGLE,
                (true, 0) => desk::DMX_CSV_COARSE,
                (true, _) => desk::DMX_CSV_FINE,
            }));
            write!(
                out,
                "{},{},{},{},{},{},{},{role},{bits},0,{maximum},{target},{range}\r\n",
                idx + 1,
                b.universe,
                b.channel,
                b.channel + patch.footprint - 1,
                patch.footprint,
                patch.coarse() + byte,
                patch.offset + byte + 1
            )
            .expect("writing to String");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_channels_have_one_mapping_id_and_end_at_512() {
        let mut router = DmxRouter::default();
        router.set_source(Some("192.168.22.33".parse().unwrap()));
        assert!(router.preset(DmxPreset::FineFaders, 32767, 497));
        assert!(
            router.patch(make_patch(0, 15, 1, 1, false, DmxTarget::ClipTrigger(3, 59)).unwrap())
        );
        let text = sheet(router.patches(), true);
        assert!(text.starts_with('\u{feff}'));
        assert!(!text.contains("192.168."));
        let rows = text.lines().collect::<Vec<_>>();
        assert_eq!(rows.len(), 18);
        assert!(rows[1].starts_with("1,0,15,15,1,15,1,"));
        assert!(rows[1].contains(",8,0,255,"));
        assert!(rows[1].contains("L4 / C60"));
        assert!(rows[16].starts_with("9,32767,497,512,16,511,15,"));
        assert!(rows[17].starts_with("9,32767,497,512,16,512,16,"));
        assert!(rows[17].contains(",16,0,65535,"));
        assert!(text.ends_with("\r\n"));
        let zh = sheet(router.patches(), false);
        assert_ne!(zh, text);
        assert!(zh.contains(desk::DMX_CSV_FINE.0));
        assert_eq!(
            quoted("field, with \"quotes\""),
            "\"field, with \"\"quotes\"\"\""
        );
    }
}
