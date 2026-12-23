// Konversi QRIS statis -> dinamis (format EMVCo MPM)
// - Tag 01: "11" (statis) -> "12" (dinamis)
// - Tag 54 (nominal) disisipkan sebelum tag 58
// - Tag 63 (CRC16-CCITT-FALSE) dihitung ulang

pub fn crc16(s: &str) -> String {
    let mut crc: u16 = 0xFFFF;
    for b in s.bytes() {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    format!("{:04X}", crc)
}

pub fn parse_tlv(s: &str) -> Result<Vec<(String, String)>, String> {
    let c: Vec<char> = s.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() {
        if i + 4 > c.len() {
            return Err(format!("Format QRIS tidak valid di posisi {}", i));
        }
        let tag: String = c[i..i + 2].iter().collect();
        let len_s: String = c[i + 2..i + 4].iter().collect();
        if !tag.chars().all(|x| x.is_ascii_digit()) || !len_s.chars().all(|x| x.is_ascii_digit()) {
            return Err(format!("Format QRIS tidak valid di posisi {}", i));
        }
        let len: usize = len_s.parse().unwrap();
        if i + 4 + len > c.len() {
            return Err(format!("Panjang data tag {} tidak sesuai", tag));
        }
        out.push((tag, c[i + 4..i + 4 + len].iter().collect()));
        i += 4 + len;
    }
    Ok(out)
}

fn build(tlv: &[(String, String)]) -> String {
    tlv.iter().map(|(t, v)| format!("{}{:02}{}", t, v.chars().count(), v)).collect()
}

pub struct Info {
    pub merchant_name: String,
    pub city: String,
    pub is_static: bool,
}

pub fn validate(q: &str) -> Result<Info, String> {
    let q = q.trim();
    if !q.starts_with("000201") {
        return Err("Bukan payload QRIS (harus diawali 000201)".into());
    }
    let tlv = parse_tlv(q)?;
    match tlv.last() {
        Some((t, v)) if t == "63" => {
            let body: String = q.chars().take(q.chars().count() - 4).collect();
            if crc16(&body) != v.to_uppercase() {
                return Err("CRC tidak cocok — payload mungkin salah salin".into());
            }
        }
        _ => return Err("Tag CRC (63) tidak ditemukan".into()),
    }
    let get = |t: &str| tlv.iter().find(|(a, _)| a == t).map(|(_, b)| b.clone());
    Ok(Info {
        merchant_name: get("59").unwrap_or("-".into()),
        city: get("60").unwrap_or("-".into()),
        is_static: get("01").as_deref() == Some("11"),
    })
}

pub fn to_dynamic(static_qris: &str, amount: i64) -> Result<String, String> {
    if amount <= 0 {
        return Err("Nominal tidak valid".into());
    }
    let mut tlv: Vec<(String, String)> = parse_tlv(static_qris.trim())?
        .into_iter()
        .filter(|(t, _)| t != "63" && t != "54")
        .map(|(t, v)| if t == "01" { (t, "12".to_string()) } else { (t, v) })
        .collect();
    let amt = ("54".to_string(), amount.to_string());
    match tlv.iter().position(|(t, _)| t.parse::<u32>().unwrap_or(0) > 54) {
        Some(i) => tlv.insert(i, amt),
        None => tlv.push(amt),
    }
    let body = build(&tlv) + "6304";
    let crc = crc16(&body);
    Ok(body + &crc)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn b(a: &[(&str, &str)]) -> String {
        a.iter().map(|(t, v)| format!("{}{:02}{}", t, v.len(), v)).collect()
    }
    #[test]
    fn crc_vector() {
        assert_eq!(crc16("123456789"), "29B1");
    }
    #[test]
    fn convert() {
        let mai = b(&[("00", "ID.DANA.WWW"), ("01", "936009153000000001"), ("02", "000000000000000"), ("03", "UMI")]);
        let body = b(&[("00", "01"), ("01", "11"), ("26", &mai), ("52", "5999"), ("53", "360"), ("58", "ID"),
            ("59", "TOKO TEST"), ("60", "JAKARTA")]) + "6304";
        let st = body.clone() + &crc16(&body);
        assert!(validate(&st).unwrap().is_static);
        let d = to_dynamic(&st, 10037).unwrap();
        let info = validate(&d).unwrap();
        assert!(!info.is_static);
        assert!(d.contains("53033605405100375802ID"));
        assert_eq!(info.merchant_name, "TOKO TEST");
    }
}
