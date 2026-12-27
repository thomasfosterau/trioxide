//! `openAsBlob` of `node:fs`: a blob whose bytes stay in a file until something reads them.

use std::{
    fs::{self, File},
    io::{self, Read as _, Seek, SeekFrom},
    path::PathBuf,
    rc::Rc,
    time::SystemTime,
};

use trioxide_ecma::{self as js, Call, Completion, ErrorKind, JsString, Object};

use super::{Read, Source, of_source};
use crate::{
    errors::{check_object, check_string},
    fs::path::FilePath,
    optional::provide_part,
    web_streams::common::resolved,
};

/// A file, which must stay as it was.
struct Opened {
    path: PathBuf,
    size: u64,
    changed: Option<SystemTime>,
}

#[derive(Clone)]
struct FilePart {
    file: Rc<Opened>,
    start: usize,
    length: usize,
}

impl FilePart {
    fn bytes(&self) -> io::Result<Vec<u8>> {
        let Opened {
            path,
            size,
            changed,
        } = &*self.file;
        let now = fs::metadata(path)?;
        if now.len() != *size || now.modified().ok() != *changed {
            return Err(io::ErrorKind::Other.into());
        }
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(self.start as u64))?;
        let mut bytes = vec![0; self.length];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

impl Source for FilePart {
    fn len(&self) -> usize {
        self.length
    }

    fn slice(&self, from: usize, to: usize) -> Completion<Rc<dyn Source>> {
        Ok(Rc::new(Self {
            file: self.file.clone(),
            start: self.start + from,
            length: to - from,
        }))
    }

    fn read(&self) -> Completion<Read> {
        // Node doesn't say why either.
        let message = "The blob could not be read";
        let bytes = self.bytes();
        bytes
            .map(Read::Bytes)
            .map_err(|_| js::dom_exception("NotReadableError", message))
    }
}

fn open_as_blob(call: &Call<'_>) -> Completion {
    let options = call.borrowed(1);
    let mut kind = JsString::from("");
    if !options.is_undefined() {
        check_object(options, "options")?;
        let given = js::get_v_at(options, js::site!("type"))?;
        if js::to_boolean(&given) {
            kind = check_string(&given, "options.type")?.clone();
        }
    }
    let path = FilePath::check(call.borrowed(0), "path")?.own;
    let Ok(stats) = fs::metadata(&path) else {
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_INVALID_ARG_VALUE",
            "Unable to open file as blob",
        ));
    };
    let size = stats.len();
    let part = (size > 0).then(|| {
        Rc::new(FilePart {
            file: Rc::new(Opened {
                path,
                size,
                changed: stats.modified().ok(),
            }),
            start: 0,
            length: usize::try_from(size).unwrap_or(usize::MAX),
        }) as Rc<dyn Source>
    });
    Ok(resolved(of_source(part, kind)))
}

/// `internal/fs/blob`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let open = js::native_method("openAsBlob", 1, open_as_blob);
        provide_part("fs/blob".into(), open);
        Object::new()
    });
    Ok(exports.into())
}
