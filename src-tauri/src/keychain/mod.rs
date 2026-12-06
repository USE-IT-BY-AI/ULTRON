use std::fmt;
use std::sync::Arc;

pub const BYOK_KEYCHAIN_SERVICE: &str = "com.ultron.assistant.byok";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeychainError {
    InvalidInput(String),
    Backend(String),
}

impl fmt::Display for KeychainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "invalid keychain input: {msg}"),
            Self::Backend(msg) => write!(f, "keychain backend error: {msg}"),
        }
    }
}

impl std::error::Error for KeychainError {}

impl From<KeychainError> for String {
    fn from(err: KeychainError) -> Self {
        err.to_string()
    }
}

pub trait KeychainAdapter: Send + Sync {
    fn set_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), KeychainError>;
    fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, KeychainError>;
    fn delete_secret(&self, service: &str, account: &str) -> Result<(), KeychainError>;
}

pub struct MacOsKeychainAdapter;

impl KeychainAdapter for MacOsKeychainAdapter {
    fn set_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), KeychainError> {
        let entry = keyring::Entry::new(service, account)
            .map_err(|e| KeychainError::Backend(e.to_string()))?;
        entry
            .set_password(secret)
            .map_err(|e| KeychainError::Backend(e.to_string()))
    }

    fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, KeychainError> {
        let entry = keyring::Entry::new(service, account)
            .map_err(|e| KeychainError::Backend(e.to_string()))?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(KeychainError::Backend(err.to_string())),
        }
    }

    fn delete_secret(&self, service: &str, account: &str) -> Result<(), KeychainError> {
        let entry = keyring::Entry::new(service, account)
            .map_err(|e| KeychainError::Backend(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(KeychainError::Backend(err.to_string())),
        }
    }
}

pub struct KeychainStore {
    service: String,
    adapter: Arc<dyn KeychainAdapter>,
}

impl KeychainStore {
    pub fn new(adapter: Arc<dyn KeychainAdapter>) -> Self {
        Self::with_service(BYOK_KEYCHAIN_SERVICE, adapter)
    }

    pub fn with_service(service: impl Into<String>, adapter: Arc<dyn KeychainAdapter>) -> Self {
        Self {
            service: service.into(),
            adapter,
        }
    }

    fn account_for_provider(provider: &str) -> Result<String, KeychainError> {
        let trimmed = provider.trim();
        if trimmed.is_empty() {
            return Err(KeychainError::InvalidInput(
                "provider name cannot be empty".to_string(),
            ));
        }
        Ok(format!("api_key:{trimmed}"))
    }

    pub fn set_api_key(&self, provider: &str, key: &str) -> Result<(), KeychainError> {
        let trimmed_key = key.trim();
        if trimmed_key.is_empty() {
            return Err(KeychainError::InvalidInput(
                "API key cannot be empty or whitespace".to_string(),
            ));
        }
        let account = Self::account_for_provider(provider)?;
        self.adapter.set_secret(&self.service, &account, trimmed_key)
    }

    pub fn get_api_key(&self, provider: &str) -> Result<Option<String>, KeychainError> {
        let account = Self::account_for_provider(provider)?;
        self.adapter.get_secret(&self.service, &account)
    }

    pub fn remove_api_key(&self, provider: &str) -> Result<(), KeychainError> {
        let account = Self::account_for_provider(provider)?;
        self.adapter.delete_secret(&self.service, &account)
    }

    pub fn has_api_key(&self, provider: &str) -> Result<bool, KeychainError> {
        Ok(self.get_api_key(provider)?.is_some())
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub(crate) struct InMemoryKeychainAdapter {
        entries: Mutex<HashMap<(String, String), String>>,
    }

    impl InMemoryKeychainAdapter {
        pub(crate) fn new() -> Self {
            Self::default()
        }
    }

    impl KeychainAdapter for InMemoryKeychainAdapter {
        fn set_secret(
            &self,
            service: &str,
            account: &str,
            secret: &str,
        ) -> Result<(), KeychainError> {
            self.entries
                .lock()
                .map_err(|_| KeychainError::Backend("test keychain lock poisoned".to_string()))?
                .insert(
                    (service.to_string(), account.to_string()),
                    secret.to_string(),
                );
            Ok(())
        }

        fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, KeychainError> {
            let guard = self
                .entries
                .lock()
                .map_err(|_| KeychainError::Backend("test keychain lock poisoned".to_string()))?;
            Ok(guard
                .get(&(service.to_string(), account.to_string()))
                .cloned())
        }

        fn delete_secret(&self, service: &str, account: &str) -> Result<(), KeychainError> {
            self.entries
                .lock()
                .map_err(|_| KeychainError::Backend("test keychain lock poisoned".to_string()))?
                .remove(&(service.to_string(), account.to_string()));
            Ok(())
        }
    }
}
