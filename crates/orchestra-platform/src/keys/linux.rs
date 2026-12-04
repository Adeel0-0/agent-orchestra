//! The Secret Service on Linux, used the way go-keyring v0.2.8 does
//! (`keyring_unix.go` and `secret_service/secret_service.go`): items carry the
//! attributes `username` and `service`, live in the "login" collection (or the default
//! one when there is no "login"), and hold the key as plain UTF-8 text.

use std::collections::HashMap;

use secret_service::EncryptionType;
use secret_service::blocking::{Collection, Item, SecretService};

use super::{StoreError, text_from_bytes};

/// The path of the "login" collection, which go-keyring prefers.
const LOGIN_COLLECTION: &str = "/org/freedesktop/secrets/collection/login";
/// The content type go-keyring gives a saved secret.
const CONTENT_TYPE: &str = "text/plain; charset=utf8";

fn store_error(err: &secret_service::Error) -> StoreError {
    StoreError::Other(err.to_string())
}

/// Connects with a plain (unencrypted) session, as go-keyring opens one. The D-Bus
/// session bus only reaches processes of the same user.
fn connect() -> Result<SecretService<'static>, StoreError> {
    SecretService::connect(EncryptionType::Plain).map_err(|err| store_error(&err))
}

/// go-keyring's `GetLoginCollection`: "login" when the service lists it, else the
/// collection behind the "default" alias.
fn login_collection<'a>(service: &'a SecretService<'a>) -> Result<Collection<'a>, StoreError> {
    if let Ok(all) = service.get_all_collections()
        && let Some(login) = all
            .into_iter()
            .find(|collection| collection.collection_path.as_str() == LOGIN_COLLECTION)
    {
        return Ok(login);
    }
    service
        .get_default_collection()
        .map_err(|err| store_error(&err))
}

fn attributes<'a>(service: &'a str, account: &'a str) -> HashMap<&'a str, &'a str> {
    HashMap::from([("username", account), ("service", service)])
}

/// go-keyring's `findItem`: unlocks the collection and returns the first match.
fn find_item<'a>(
    collection: &'a Collection<'a>,
    service: &str,
    account: &str,
) -> Result<Option<Item<'a>>, StoreError> {
    collection.unlock().map_err(|err| store_error(&err))?;
    let mut found = collection
        .search_items(attributes(service, account))
        .map_err(|err| store_error(&err))?;
    if found.is_empty() {
        return Ok(None);
    }
    Ok(Some(found.swap_remove(0)))
}

pub(super) fn get(service: &str, account: &str) -> Result<Option<String>, StoreError> {
    let secrets = connect()?;
    let collection = login_collection(&secrets)?;
    let Some(item) = find_item(&collection, service, account)? else {
        return Ok(None);
    };
    item.unlock().map_err(|err| store_error(&err))?;
    let secret = item.get_secret().map_err(|err| store_error(&err))?;
    Ok(Some(text_from_bytes(&secret)))
}

pub(super) fn set(service: &str, account: &str, value: &str) -> Result<(), StoreError> {
    let secrets = connect()?;
    let collection = login_collection(&secrets)?;
    collection.unlock().map_err(|err| store_error(&err))?;
    let label = format!("Password for '{account}' on '{service}'");
    collection
        .create_item(
            &label,
            attributes(service, account),
            value.as_bytes(),
            true,
            CONTENT_TYPE,
        )
        .map_err(|err| store_error(&err))?;
    Ok(())
}

#[cfg(feature = "parity-tools")]
pub(super) fn delete(service: &str, account: &str) -> Result<(), StoreError> {
    let secrets = connect()?;
    let collection = login_collection(&secrets)?;
    match find_item(&collection, service, account)? {
        Some(item) => item.delete().map_err(|err| store_error(&err)),
        None => Ok(()),
    }
}

#[cfg(all(test, feature = "parity-tools"))]
mod tests {
    use super::{delete, get, set};

    const SERVICE: &str = "agent-orchestra-parity-probe";
    const ACCOUNT: &str = "probe";

    /// Needs a running Secret Service, so CI runs it with `--ignored` inside its
    /// D-Bus session. Unlike the key tool, a failure here shows the keyring's own
    /// error, which the app hides behind Go's generic message. Test names only.
    #[test]
    #[ignore = "needs a running Secret Service"]
    fn the_secret_service_saves_reads_and_deletes_a_test_key() {
        let check = |step: &str, result: Result<(), String>| {
            if let Err(err) = result {
                panic!("{step}: {err}");
            }
        };
        check(
            "delete before",
            delete(SERVICE, ACCOUNT).map_err(|e| format!("{e:?}")),
        );
        check(
            "read missing",
            get(SERVICE, ACCOUNT)
                .map_err(|e| format!("{e:?}"))
                .and_then(|got| got.map_or(Ok(()), |_| Err("found a key".to_owned()))),
        );
        check(
            "save",
            set(SERVICE, ACCOUNT, "fake-probe-value").map_err(|e| format!("{e:?}")),
        );
        check(
            "read saved",
            get(SERVICE, ACCOUNT)
                .map_err(|e| format!("{e:?}"))
                .and_then(|got| {
                    if got.as_deref() == Some("fake-probe-value") {
                        Ok(())
                    } else {
                        Err(format!("read back {got:?}"))
                    }
                }),
        );
        check(
            "delete after",
            delete(SERVICE, ACCOUNT).map_err(|e| format!("{e:?}")),
        );
    }
}
