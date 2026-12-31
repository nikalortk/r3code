//! Reads the settings that T3 Code's desktop app keeps for itself.
//!
//! They are in Chromium's local storage, a [LevelDB](https://github.com/google/leveldb/tree/main/doc)
//! database. T3 Code usually has it open, so this neither locks nor changes it: files that are
//! replaced while they are read are read again.

use std::{fs, fs::File, io, ops::Range, os::unix::fs::FileExt, path::Path};

/// What the keys of T3 Code's own page start with.
const PAGE: &[u8] = b"_t3code://app\0\x01";
const ATTEMPTS: usize = 5;

/// Returns the value of each key, or `None` for a key without one.
pub fn read<const N: usize>(folder: &Path, keys: [&str; N]) -> io::Result<[Option<String>; N]> {
    let mut wanted = keys.map(|key| Wanted { key: [PAGE, key.as_bytes()].concat(), newest: None });
    let mut attempt = 1;
    loop {
        let before = manifest(folder)?;
        let result = read_files(folder, &before, &mut wanted);
        // Files are only replaced together with the manifest.
        if manifest(folder)? == before && (result.is_ok() || attempt == ATTEMPTS) {
            result?;
            return Ok(wanted.map(|wanted| wanted.newest.and_then(|(_, value)| text(&value?))));
        }
        if attempt == ATTEMPTS {
            return Err(io::Error::other("the settings kept changing"));
        }
        attempt += 1;
        wanted.iter_mut().for_each(|wanted| wanted.newest = None);
    }
}

struct Wanted {
    key: Vec<u8>,
    /// Its number, and the value unless it was removed.
    newest: Option<(u64, Option<Vec<u8>>)>,
}

impl Wanted {
    fn offer(&mut self, key: &[u8], sequence: u64, value: Option<&[u8]>) {
        if self.key == key && self.newest.as_ref().is_none_or(|(newest, _)| *newest <= sequence) {
            self.newest = Some((sequence, value.map(<[u8]>::to_vec)));
        }
    }
}

/// The first byte says how the characters are stored.
fn text(value: &[u8]) -> Option<String> {
    match value.split_first()? {
        (1, latin) => Some(latin.iter().map(|byte| char::from(*byte)).collect()),
        (0, wide) => {
            let units: Vec<u16> = wide.as_chunks::<2>().0.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
            Some(String::from_utf16_lossy(&units))
        }
        _ => None,
    }
}

fn manifest(folder: &Path) -> io::Result<Vec<u8>> {
    let name = fs::read_to_string(folder.join("CURRENT"))?;
    fs::read(folder.join(name.trim_end()))
}

fn read_files(folder: &Path, manifest: &[u8], wanted: &mut [Wanted]) -> io::Result<()> {
    let (tables, first_log) = files(manifest).ok_or_else(damaged)?;
    for number in tables {
        // Older versions of LevelDB have another name for these.
        let file = File::open(folder.join(format!("{number:06}.ldb")))
            .or_else(|_| File::open(folder.join(format!("{number:06}.sst"))))?;
        read_table(&file, wanted)?;
    }
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let number = path.file_stem().and_then(|name| name.to_str()?.parse::<u64>().ok());
        if path.extension().is_some_and(|extension| extension == "log") && number.is_some_and(|n| n >= first_log) {
            for batch in records(&fs::read(path)?) {
                read_batch(&batch, wanted);
            }
        }
    }
    Ok(())
}

/// The tables that are in use, and the first log that is not in one of them yet.
fn files(manifest: &[u8]) -> Option<(Vec<u64>, u64)> {
    let (mut tables, mut first_log) = (Vec::new(), 0);
    for record in records(manifest) {
        let mut edit = Bytes(&record);
        while !edit.0.is_empty() {
            match edit.varint()? {
                // The name of the order that keys are in.
                1 => _ = edit.slice()?,
                2 => first_log = edit.varint()?,
                3 | 4 | 9 => _ = edit.varint()?,
                5 => _ = (edit.varint()?, edit.slice()?),
                6 => {
                    let (_, removed) = (edit.varint()?, edit.varint()?);
                    tables.retain(|table| *table != removed);
                }
                7 => {
                    let (_, added, _) = (edit.varint()?, edit.varint()?, edit.varint()?);
                    _ = (edit.slice()?, edit.slice()?);
                    tables.push(added);
                }
                _ => return None,
            }
        }
    }
    Some((tables, first_log))
}

/// Puts the records of a log or manifest back together. The last one may still be missing a part.
fn records(log: &[u8]) -> Vec<Vec<u8>> {
    const BLOCK: usize = 32 * 1024;
    const HEADER: usize = 7;
    let (mut records, mut record) = (Vec::new(), Vec::new());
    for block in log.chunks(BLOCK) {
        let mut rest = block;
        while let Some((header, after)) = rest.split_first_chunk::<HEADER>() {
            let length = usize::from(u16::from_le_bytes([header[4], header[5]]));
            let Some((part, after)) = after.split_at_checked(length) else { break };
            match header[6] {
                1 => records.push(part.to_vec()),
                2 => record = part.to_vec(),
                3 => record.extend(part),
                4 => {
                    record.extend(part);
                    records.push(std::mem::take(&mut record));
                }
                _ => break,
            }
            rest = after;
        }
    }
    records
}

/// Reads what was written since the last table.
fn read_batch(batch: &[u8], wanted: &mut [Wanted]) -> Option<()> {
    let mut bytes = Bytes(batch);
    let first = u64::from_le_bytes(bytes.take(8)?.try_into().ok()?);
    let count = u32::from_le_bytes(bytes.take(4)?.try_into().ok()?);
    for sequence in first..first + u64::from(count) {
        let is_removed = bytes.take(1)? == [0];
        let key = bytes.slice()?;
        let value = if is_removed { None } else { Some(bytes.slice()?) };
        wanted.iter_mut().for_each(|wanted| wanted.offer(key, sequence, value));
    }
    Some(())
}

/// Reads only the parts of a table that may have one of the keys.
fn read_table(file: &File, wanted: &mut [Wanted]) -> io::Result<()> {
    const FOOTER: usize = 48;
    let size = usize::try_from(file.metadata()?.len()).map_err(|_| damaged())?;
    let footer = read_range(file, size.checked_sub(FOOTER).ok_or_else(damaged)?..size, size)?;
    let mut handles = Bytes(&footer);
    let index = handles.range().and_then(|_| handles.range()).ok_or_else(damaged)?;
    let mut from = Vec::new();
    for (key, handle) in entries(&read_block(file, index, size)?).ok_or_else(damaged)? {
        let to = user_key(&key).ok_or_else(damaged)?.0;
        if wanted.iter().any(|wanted| from <= wanted.key && *wanted.key <= *to) {
            let range = Bytes(&handle).range().ok_or_else(damaged)?;
            for (key, value) in entries(&read_block(file, range, size)?).ok_or_else(damaged)? {
                let (key, sequence, is_removed) = user_key(&key).ok_or_else(damaged)?;
                wanted.iter_mut().for_each(|wanted| wanted.offer(key, sequence, (!is_removed).then_some(&value)));
            }
        }
        from = to.to_vec();
    }
    Ok(())
}

fn read_range(file: &File, range: Range<usize>, size: usize) -> io::Result<Vec<u8>> {
    if range.end > size {
        return Err(damaged());
    }
    let mut bytes = vec![0; range.len()];
    file.read_exact_at(&mut bytes, range.start as u64)?;
    Ok(bytes)
}

fn read_block(file: &File, range: Range<usize>, size: usize) -> io::Result<Vec<u8>> {
    // How the block is compressed, and a checksum.
    const TRAILER: usize = 5;
    let length = range.len();
    let mut block = read_range(file, range.start..range.end + TRAILER, size)?;
    let kind = block[length];
    block.truncate(length);
    match kind {
        0 => Ok(block),
        1 => decompress(&block).ok_or_else(damaged),
        _ => Err(damaged()),
    }
}

/// The keys and values of a block. Each key leaves out what it has in common with the one before.
fn entries(block: &[u8]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    let (rest, restarts) = block.split_last_chunk::<4>()?;
    let restarts = usize::try_from(u32::from_le_bytes(*restarts)).ok()?;
    let mut bytes = Bytes(rest.get(..rest.len().checked_sub(restarts.checked_mul(4)?)?)?);
    let (mut entries, mut key) = (Vec::new(), Vec::new());
    while !bytes.0.is_empty() {
        let (shared, own, value) = (bytes.size()?, bytes.size()?, bytes.size()?);
        key.truncate(shared);
        key.extend(bytes.take(own)?);
        entries.push((key.clone(), bytes.take(value)?.to_vec()));
    }
    Some(entries)
}

/// Takes the change's number, and whether it removed the key, off the end of a table's key.
fn user_key(key: &[u8]) -> Option<(&[u8], u64, bool)> {
    let (key, tag) = key.split_last_chunk::<8>()?;
    let tag = u64::from_le_bytes(*tag);
    Some((key, tag >> 8, tag & 0xff == 0))
}

/// Undoes [Snappy](https://github.com/google/snappy/blob/main/format_description.txt).
fn decompress(block: &[u8]) -> Option<Vec<u8>> {
    const MOST: usize = 64 * 1024 * 1024;
    let mut bytes = Bytes(block);
    let size = bytes.size().filter(|size| *size <= MOST)?;
    let mut out = Vec::with_capacity(size);
    let number = |bytes: &[u8]| bytes.iter().rev().fold(0, |number, byte| (number << 8) | usize::from(*byte));
    while !bytes.0.is_empty() {
        let tag = usize::from(bytes.take(1)?[0]);
        let (length, distance) = match tag & 3 {
            0 => {
                let length = match tag >> 2 {
                    short @ 0..60 => short,
                    long => number(bytes.take(long - 59)?),
                };
                out.extend(bytes.take(length + 1)?);
                continue;
            }
            1 => ((tag >> 2 & 7) + 4, (tag >> 5) << 8 | number(bytes.take(1)?)),
            2 => ((tag >> 2) + 1, number(bytes.take(2)?)),
            _ => ((tag >> 2) + 1, number(bytes.take(4)?)),
        };
        let start = out.len().checked_sub(distance).filter(|start| *start < out.len())?;
        // The part may repeat itself, so it can only be copied byte by byte.
        for index in start..start + length {
            out.push(out[index]);
        }
    }
    (out.len() == size).then_some(out)
}

fn damaged() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "the settings can't be read")
}

/// What is left to read.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(taken)
    }

    fn varint(&mut self) -> Option<u64> {
        let mut number = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.take(1)?[0];
            number |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some(number);
            }
        }
        None
    }

    fn size(&mut self) -> Option<usize> {
        self.varint()?.try_into().ok()
    }

    fn slice(&mut self) -> Option<&'a [u8]> {
        let length = self.size()?;
        self.take(length)
    }

    /// Where a block is in its table.
    fn range(&mut self) -> Option<Range<usize>> {
        let (start, length) = (self.size()?, self.size()?);
        Some(start..start.checked_add(length)?)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn varint(mut number: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        while number >= 0x80 {
            bytes.push(number as u8 | 0x80);
            number >>= 7;
        }
        bytes.push(number as u8);
        bytes
    }

    fn slice(bytes: &[u8]) -> Vec<u8> {
        [&varint(bytes.len()), bytes].concat()
    }

    fn stored_key(key: &str) -> Vec<u8> {
        [PAGE, key.as_bytes()].concat()
    }

    fn latin(value: &str) -> Vec<u8> {
        [&[1], value.as_bytes()].concat()
    }

    /// Cuts records at the ends of blocks, as LevelDB does.
    fn log(records: &[Vec<u8>]) -> Vec<u8> {
        const BLOCK: usize = 32 * 1024;
        let mut log = Vec::new();
        for record in records {
            let (mut rest, mut is_first) = (record.as_slice(), true);
            loop {
                let mut room = BLOCK - log.len() % BLOCK;
                if room < 7 {
                    log.resize(log.len() + room, 0);
                    room = BLOCK;
                }
                let (part, after) = rest.split_at(rest.len().min(room - 7));
                let kind = match (is_first, after.is_empty()) {
                    (true, true) => 1,
                    (true, false) => 2,
                    (false, false) => 3,
                    (false, true) => 4,
                };
                log.extend([0; 4]);
                log.extend((part.len() as u16).to_le_bytes());
                log.push(kind);
                log.extend(part);
                (rest, is_first) = (after, false);
                if rest.is_empty() {
                    break;
                }
            }
        }
        log
    }

    fn batch(sequence: u64, changes: &[(&str, Option<Vec<u8>>)]) -> Vec<u8> {
        let mut batch = [&sequence.to_le_bytes()[..], &(changes.len() as u32).to_le_bytes()].concat();
        for (key, value) in changes {
            batch.push(value.is_some().into());
            batch.extend(slice(&stored_key(key)));
            batch.extend(value.iter().flat_map(|value| slice(value)));
        }
        batch
    }

    /// Entries that leave out what they share with the one before.
    fn block(entries: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
        let (mut block, mut last) = (Vec::new(), &[][..]);
        for (key, value) in entries {
            let shared = key.iter().zip(last).take_while(|(one, two)| one == two).count();
            block.extend([varint(shared), varint(key.len() - shared), varint(value.len())].concat());
            block.extend(&key[shared..]);
            block.extend(value);
            last = key;
        }
        block.extend([0, 0, 0, 0, 1, 0, 0, 0]);
        block
    }

    /// A table with one block for each entry, compressed without any repetition.
    fn table(entries: &[(&str, u64, Option<Vec<u8>>)]) -> Vec<u8> {
        let (mut table, mut index) = (Vec::new(), Vec::new());
        let add = |table: &mut Vec<u8>, block: Vec<u8>, is_compressed: bool| {
            let block = if is_compressed {
                let parts = block.chunks(60).flat_map(|part| [&[(part.len() as u8 - 1) << 2], part].concat());
                varint(block.len()).into_iter().chain(parts).collect()
            } else {
                block
            };
            let handle = [varint(table.len()), varint(block.len())].concat();
            table.extend(block);
            table.extend([is_compressed.into(), 0, 0, 0, 0]);
            handle
        };
        for (key, sequence, value) in entries {
            let tag = sequence << 8 | u64::from(value.is_some());
            let key = [stored_key(key), tag.to_le_bytes().to_vec()].concat();
            let handle = add(&mut table, block(&[(key.clone(), value.clone().unwrap_or_default())]), true);
            index.push((key, handle));
        }
        let index = add(&mut table, block(&index), false);
        let mut footer = [varint(0), varint(0), index].concat();
        footer.resize(48, 0);
        table.extend(footer);
        table
    }

    fn manifest(first_log: usize, tables: &[usize], removed: &[usize]) -> Vec<u8> {
        let name = [vec![1], slice(b"leveldb.BytewiseComparator")].concat();
        let mut edit = [vec![2], varint(first_log), vec![3], varint(99), vec![4], varint(1000)].concat();
        for number in tables.iter().chain(removed) {
            edit.extend([vec![7, 0], varint(*number), varint(1000), slice(b"a"), slice(b"b")].concat());
        }
        for number in removed {
            edit.extend([vec![5, 1], slice(b"a"), vec![6, 0], varint(*number)].concat());
        }
        log(&[name, edit])
    }

    /// Writes a database that only has a log.
    pub fn write(folder: &Path, values: &[(&str, &str)]) {
        fs::create_dir_all(folder).unwrap();
        let values: Vec<_> = values.iter().map(|(key, value)| (*key, Some(latin(value)))).collect();
        fs::write(folder.join("000003.log"), log(&[batch(1, &values)])).unwrap();
        fs::write(folder.join("MANIFEST-000001"), super::tests::manifest(3, &[], &[])).unwrap();
        fs::write(folder.join("CURRENT"), "MANIFEST-000001\n").unwrap();
    }

    #[test]
    fn the_newest_values_are_found() {
        let folder = std::env::temp_dir().join(format!("r3code-storage-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = |name: &str, bytes: Vec<u8>| fs::write(folder.join(name), bytes).unwrap();
        file("CURRENT", b"MANIFEST-000007\n".to_vec());
        file("MANIFEST-000007", manifest(6, &[4, 5], &[3]));
        let old = |value: &str| Some(latin(value));
        // This one isn't in use any more.
        file("000003.ldb", table(&[("a", 50, old("gone"))]));
        file(
            "000004.ldb",
            table(&[("a", 7, old("new")), ("b", 8, None), ("c", 3, old("c1")), ("long", 9, old(&"x".repeat(300)))]),
        );
        file("000005.ldb", table(&[("a", 2, old("old")), ("b", 2, old("b1")), ("d", 5, old("d1"))]));
        // As is this.
        file("000002.log", log(&[batch(70, &[("a", old("gone"))])]));
        let wide = [&[0][..], &"ჰი".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()].concat();
        let mut current = log(&[
            batch(20, &[("c", old("c2")), ("filler", old(&"y".repeat(70_000)))]),
            batch(22, &[("d", None), ("e", Some(wide)), ("c", Some([1, b'\xe9'].to_vec()))]),
        ]);
        // The last record is still being written.
        current.extend(&log(&[batch(30, &[("a", old("not yet"))])])[..20]);
        file("000006.log", current);

        let read = super::read(&folder, ["a", "b", "c", "d", "e", "long", "none"]).unwrap();
        let expected = [Some("new"), None, Some("é"), None, Some("ჰი"), Some(&"x".repeat(300)), None];
        assert_eq!(read, expected.map(|value| value.map(str::to_owned)));

        file("000004.ldb", b"nonsense".repeat(20));
        assert_eq!(super::read(&folder, ["a"]).unwrap_err().kind(), io::ErrorKind::InvalidData);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(super::read(&folder, ["a"]).unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn compressed_blocks_may_repeat_themselves() {
        // "ab", then six bytes from two back, then three bytes from eight back.
        assert_eq!(
            decompress(&[11, 1 << 2, b'a', b'b', 5 << 2 | 2, 2, 0, 2 << 2 | 3, 8, 0, 0, 0]).unwrap(),
            b"abababababa"
        );
        assert_eq!(decompress(&[5, 0, b'a', 1, 1]).unwrap(), b"aaaaa");
        assert_eq!(decompress(&[5, 0, b'a', 1, 2]), None);
        assert_eq!(decompress(&[9, 0, b'a']), None);
    }
}
