use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

pub(crate) fn write_csv(
    path: &Path,
    header: &[&str],
    rows: impl IntoIterator<Item = Vec<String>>,
) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut file = File::create(path)?;
    write_csv_row(
        &mut file,
        header.iter().map(|cell| (*cell).to_owned()).collect(),
    )?;
    for row in rows {
        write_csv_row(&mut file, row)?;
    }
    Ok(())
}

fn write_csv_row(writer: &mut impl Write, cells: Vec<String>) -> io::Result<()> {
    for (index, cell) in cells.into_iter().enumerate() {
        if index > 0 {
            writer.write_all(b",")?;
        }
        writer.write_all(csv_escape(&cell).as_bytes())?;
    }
    writer.write_all(b"\n")
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') || value.contains('\r') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}
