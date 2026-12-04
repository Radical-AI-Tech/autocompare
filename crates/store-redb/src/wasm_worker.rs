//! Dedicated Web Worker `wasm-bindgen` bindings for [`crate::RedbStore`].
//!
//! Exposes [`WasmOpfsStore`] to JavaScript inside a Browser Dedicated Web Worker
//! (`DedicatedWorkerGlobalScope`), delegating directly to [`crate::RedbStore::open_opfs`]
//! over an Origin Private File System `FileSystemSyncAccessHandle`.

#![forbid(unsafe_code)]

use autocompare_store_api::StorageBackend;
use js_sys::{Array, Uint8Array};
use wasm_bindgen::prelude::*;
use web_sys::FileSystemSyncAccessHandle;

use crate::RedbStore;

fn to_js_err(err: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&err.to_string())
}

/// JS-callable `RedbStore` handle for Dedicated Web Workers.
#[wasm_bindgen]
pub struct WasmOpfsStore {
    inner: RedbStore,
}

#[wasm_bindgen]
impl WasmOpfsStore {
    /// Opens or recovers an upstream `redb` database over an OPFS `FileSystemSyncAccessHandle`.
    ///
    /// # Errors
    ///
    /// Returns a JS string error if OPFS I/O or `redb` integrity checks fail.
    #[wasm_bindgen(constructor)]
    pub fn new(handle: FileSystemSyncAccessHandle) -> Result<Self, JsValue> {
        let inner = RedbStore::open_opfs(handle).map_err(to_js_err)?;
        Ok(Self { inner })
    }

    /// Opens an ephemeral in-memory `redb` database inside Wasm.
    ///
    /// # Errors
    ///
    /// Returns a JS string error if `redb` initialization fails.
    #[wasm_bindgen(js_name = "openInMemory")]
    pub fn open_in_memory() -> Result<Self, JsValue> {
        let inner = RedbStore::open_in_memory().map_err(to_js_err)?;
        Ok(Self { inner })
    }

    /// Reads a UTF-8 string value stored under `(table, key)`, or `undefined`/`null` if absent.
    ///
    /// # Errors
    ///
    /// Returns a JS error if the identifiers are invalid, reading fails, or bytes are non-UTF-8.
    #[wasm_bindgen(js_name = "getUtf8")]
    pub fn get_utf8(&self, table: &str, key: &str) -> Result<Option<String>, JsValue> {
        let Some(bytes) = self.inner.get(table, key).map_err(to_js_err)? else {
            return Ok(None);
        };
        let text = String::from_utf8(bytes).map_err(to_js_err)?;
        Ok(Some(text))
    }

    /// Reads a raw byte buffer (`Uint8Array`) stored under `(table, key)`.
    ///
    /// # Errors
    ///
    /// Returns a JS error if identifiers are invalid or reading fails.
    #[wasm_bindgen(js_name = "getBytes")]
    pub fn get_bytes(&self, table: &str, key: &str) -> Result<Option<Uint8Array>, JsValue> {
        let Some(bytes) = self.inner.get(table, key).map_err(to_js_err)? else {
            return Ok(None);
        };
        Ok(Some(Uint8Array::from(bytes.as_slice())))
    }

    /// Writes a UTF-8 string under `(table, key)` inside an atomic `redb` transaction.
    ///
    /// # Errors
    ///
    /// Returns a JS error if identifiers are invalid or committing fails.
    #[wasm_bindgen(js_name = "putUtf8")]
    pub fn put_utf8(&self, table: &str, key: &str, value: &str) -> Result<(), JsValue> {
        self.inner
            .put(table, key, value.as_bytes())
            .map_err(to_js_err)
    }

    /// Writes raw bytes under `(table, key)` inside an atomic `redb` transaction.
    ///
    /// # Errors
    ///
    /// Returns a JS error if identifiers are invalid or committing fails.
    #[wasm_bindgen(js_name = "putBytes")]
    pub fn put_bytes(&self, table: &str, key: &str, value: &[u8]) -> Result<(), JsValue> {
        self.inner.put(table, key, value).map_err(to_js_err)
    }

    /// Removes `(table, key)` idempotently.
    ///
    /// # Errors
    ///
    /// Returns a JS error if identifiers are invalid or committing fails.
    pub fn del(&self, table: &str, key: &str) -> Result<(), JsValue> {
        self.inner.del(table, key).map_err(to_js_err)
    }

    /// Lists all keys in `table` in ascending lexicographical order as a JS `string[]`.
    ///
    /// # Errors
    ///
    /// Returns a JS error if `table` is invalid or reading fails.
    pub fn list(&self, table: &str) -> Result<Array, JsValue> {
        let keys = self.inner.list(table).map_err(to_js_err)?;
        let arr = Array::new();
        for key in keys {
            arr.push(&JsValue::from_str(&key));
        }
        Ok(arr)
    }
}
