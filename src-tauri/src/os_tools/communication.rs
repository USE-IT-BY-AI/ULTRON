use super::{run_checked_command, run_osascript, wait_slot_timeout, AsyncResultSlot, OsToolError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactInfo {
    pub identifier: String,
    pub full_name: String,
    pub phones: Vec<String>,
    pub emails: Vec<String>,
    pub organization: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateContactInput {
    pub given_name: String,
    pub family_name: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub organization: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateContactInput {
    pub contact_id: Option<String>,
    pub query: Option<String>,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub organization: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageService {
    Auto,
    IMessage,
    Sms,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailSummary {
    pub message_id: Option<String>,
    pub subject: String,
    pub sender: String,
    pub date_received: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailDraftInput {
    pub recipient: String,
    pub subject: String,
    pub body: String,
    pub cc: Option<String>,
    pub bcc: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallKind {
    Phone,
    FaceTimeVideo,
    FaceTimeAudio,
}

pub trait CommunicationAdapter: Send + Sync {
    fn search_contacts(&self, query: &str, limit: usize) -> Result<Vec<ContactInfo>, OsToolError>;
    fn find_contact_by_id(&self, contact_id: &str) -> Result<Option<ContactInfo>, OsToolError> {
        let _ = contact_id;
        Ok(None)
    }
    fn create_contact(&self, input: &CreateContactInput) -> Result<ContactInfo, OsToolError>;
    fn update_contact(&self, input: &UpdateContactInput) -> Result<ContactInfo, OsToolError> {
        let _ = input;
        Err(OsToolError::Execution(
            "update_contact is not implemented for this adapter".to_string(),
        ))
    }
    fn delete_contact(&self, query: &str) -> Result<String, OsToolError>;
    fn delete_contact_by_id(&self, contact_id: &str) -> Result<String, OsToolError> {
        let _ = contact_id;
        Err(OsToolError::Execution(
            "delete_contact_by_id is not implemented for this adapter".to_string(),
        ))
    }
    fn send_message(
        &self,
        recipient: &str,
        body: &str,
        service: MessageService,
    ) -> Result<String, OsToolError>;
    fn open_chat(&self, recipient: &str, body: Option<&str>) -> Result<String, OsToolError>;
    fn list_unread_emails(&self, limit: usize) -> Result<Vec<EmailSummary>, OsToolError>;
    fn search_emails(&self, query: &str, limit: usize) -> Result<Vec<EmailSummary>, OsToolError>;
    fn find_email_by_id(&self, message_id: &str) -> Result<Option<EmailSummary>, OsToolError> {
        let _ = message_id;
        Ok(None)
    }
    fn draft_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError>;
    fn send_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError>;
    fn flag_or_mark_email(
        &self,
        subject_or_sender: &str,
        flag: Option<bool>,
        read: Option<bool>,
    ) -> Result<String, OsToolError>;
    fn delete_email(&self, subject_or_sender: &str) -> Result<String, OsToolError>;
    fn delete_email_by_id(&self, message_id: &str) -> Result<String, OsToolError> {
        let _ = message_id;
        Err(OsToolError::Execution(
            "delete_email_by_id is not implemented for this adapter".to_string(),
        ))
    }
    fn archive_email(&self, subject_or_sender: &str) -> Result<String, OsToolError> {
        let _ = subject_or_sender;
        Err(OsToolError::Execution(
            "archive_email is not implemented for this adapter".to_string(),
        ))
    }
    fn archive_email_by_id(&self, message_id: &str) -> Result<String, OsToolError> {
        let _ = message_id;
        Err(OsToolError::Execution(
            "archive_email_by_id is not implemented for this adapter".to_string(),
        ))
    }
    fn move_email(
        &self,
        subject_or_sender: &str,
        destination_mailbox: &str,
    ) -> Result<String, OsToolError> {
        let _ = (subject_or_sender, destination_mailbox);
        Err(OsToolError::Execution(
            "move_email is not implemented for this adapter".to_string(),
        ))
    }
    fn move_email_by_id(
        &self,
        message_id: &str,
        destination_mailbox: &str,
    ) -> Result<String, OsToolError> {
        let _ = (message_id, destination_mailbox);
        Err(OsToolError::Execution(
            "move_email_by_id is not implemented for this adapter".to_string(),
        ))
    }
    fn place_call(&self, recipient: &str, kind: CallKind) -> Result<String, OsToolError>;
}

pub fn validate_mailbox_name(raw: &str) -> Result<String, OsToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(OsToolError::InvalidInput(
            "destination mailbox name cannot be empty or contain control characters".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn is_trash_mailbox_name(mailbox: &str) -> bool {
    let lower = mailbox.trim().to_lowercase();
    if lower.is_empty() {
        return false;
    }
    let has_bin_token = lower
        .split(|c: char| !c.is_alphanumeric())
        .any(|tok| tok == "bin");
    const SUBSTRINGS: &[&str] = &[
        "trash",
        "deleted",
        "junk",
        "spam",
        // Localized trash/junk mailbox names across major macOS locales.
        "سلة",
        "المحذوفات",
        "مزعج",
        "عشوائي",
        "corbeille",
        "papierkorb",
        "papelera",
        "cestino",
        "lixeira",
        "prullenbak",
        "корзин",
        "кошик",
        "çöp",
        "废纸篓",
        "垃圾",
        "ゴミ箱",
        "迷惑メール",
        "휴지통",
        "kosz",
        "papperskorg",
        "papirkurv",
        "roskakori",
        "κάδος",
        "koš",
        "kuka",
        "coș",
        "סל",
    ];
    has_bin_token || SUBSTRINGS.iter().any(|term| lower.contains(term))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactsAuthState {
    Authorized,
    NotDetermined,
    DeniedOrRestricted,
}

pub fn check_contacts_auth_state(state: ContactsAuthState) -> Result<(), OsToolError> {
    match state {
        ContactsAuthState::Authorized => Ok(()),
        ContactsAuthState::NotDetermined | ContactsAuthState::DeniedOrRestricted => {
            Err(OsToolError::PermissionDenied(
                "Contacts access is denied or unavailable. Enable Contacts access for ULTRON in System Settings > Privacy & Security > Contacts."
                    .to_string(),
            ))
        }
    }
}

pub fn sanitize_handle_for_scheme(raw: &str) -> Result<String, OsToolError> {
    if raw.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '?' | '#' | '/' | '\\' | '&' | ':' | '%' | ';' | '<' | '>' | '"' | '\'')
    }) {
        return Err(OsToolError::InvalidInput(
            "recipient contains disallowed URI characters".to_string(),
        ));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(OsToolError::InvalidInput("recipient cannot be empty".to_string()));
    }
    Ok(trimmed.to_string())
}

pub fn build_call_url(recipient: &str, kind: CallKind) -> Result<String, OsToolError> {
    let clean = sanitize_handle_for_scheme(recipient)?;
    let url = match kind {
        CallKind::Phone => format!("tel:{clean}"),
        CallKind::FaceTimeVideo => format!("facetime://{clean}"),
        CallKind::FaceTimeAudio => format!("facetime-audio://{clean}"),
    };
    Ok(url)
}

pub fn build_chat_url(recipient: &str, body: Option<&str>) -> Result<String, OsToolError> {
    let clean = sanitize_handle_for_scheme(recipient)?;
    if let Some(msg) = body.map(str::trim).filter(|s| !s.is_empty()) {
        let encoded = msg
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect::<String>();
        Ok(format!("sms:{clean}&body={encoded}"))
    } else {
        Ok(format!("imessage://{clean}"))
    }
}

#[cfg(target_os = "macos")]
mod contacts_imp {
    use super::*;
    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, ProtocolObject};
    use objc2::AllocAnyThread;
    use objc2_contacts::{
        CNAuthorizationStatus, CNContact, CNContactEmailAddressesKey, CNContactFamilyNameKey,
        CNContactGivenNameKey, CNContactIdentifierKey, CNContactOrganizationNameKey,
        CNContactPhoneNumbersKey, CNContactStore, CNEntityType, CNKeyDescriptor,
        CNLabeledValue, CNMutableContact, CNPhoneNumber, CNSaveRequest,
    };
    use objc2_foundation::{NSArray, NSError, NSString};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    fn map_auth_status(status: CNAuthorizationStatus) -> ContactsAuthState {
        if status == CNAuthorizationStatus::Authorized {
            ContactsAuthState::Authorized
        } else if status == CNAuthorizationStatus::NotDetermined {
            ContactsAuthState::NotDetermined
        } else {
            ContactsAuthState::DeniedOrRestricted
        }
    }

    fn ensure_authorized(store: &CNContactStore) -> Result<(), OsToolError> {
        let status = unsafe { CNContactStore::authorizationStatusForEntityType(CNEntityType::Contacts) };
        let mapped = map_auth_status(status);
        if matches!(mapped, ContactsAuthState::Authorized) {
            return Ok(());
        }
        if matches!(mapped, ContactsAuthState::NotDetermined) {
            let slot: AsyncResultSlot<bool> = Arc::new((Mutex::new(None), Condvar::new()));
            let cb_slot = slot.clone();
            let block = RcBlock::new(move |granted: Bool, _err: *mut NSError| {
                if let Ok(mut guard) = cb_slot.0.lock() {
                    *guard = Some(granted.as_bool());
                    cb_slot.1.notify_all();
                }
            });
            unsafe {
                store.requestAccessForEntityType_completionHandler(CNEntityType::Contacts, &block);
            }
            if wait_slot_timeout(
                &slot,
                Duration::from_secs(10),
                "Contacts permission timed out",
            ) == Ok(true)
            {
                return Ok(());
            }
            return check_contacts_auth_state(ContactsAuthState::DeniedOrRestricted);
        }
        check_contacts_auth_state(mapped)
    }

    fn fetch_keys() -> Retained<NSArray<ProtocolObject<dyn CNKeyDescriptor>>> {
        let keys: [&NSString; 6] = unsafe {
            [
                CNContactIdentifierKey,
                CNContactGivenNameKey,
                CNContactFamilyNameKey,
                CNContactPhoneNumbersKey,
                CNContactEmailAddressesKey,
                CNContactOrganizationNameKey,
            ]
        };
        let descriptors: Vec<&ProtocolObject<dyn CNKeyDescriptor>> = keys
            .iter()
            .map(|k| ProtocolObject::from_ref(*k))
            .collect();
        NSArray::from_slice(&descriptors)
    }

    fn contact_to_info(c: &CNContact) -> ContactInfo {
        let id = unsafe { c.identifier().to_string() };
        let given = unsafe { c.givenName().to_string() };
        let family = unsafe { c.familyName().to_string() };
        let full_name = format!("{given} {family}").trim().to_string();
        let org = unsafe { c.organizationName().to_string() };
        let phones = unsafe { c.phoneNumbers() }
            .iter()
            .map(|lv| unsafe { lv.value().stringValue().to_string() })
            .collect();
        let emails = unsafe { c.emailAddresses() }
            .iter()
            .map(|lv| unsafe { lv.value().to_string() })
            .collect();
        ContactInfo {
            identifier: id,
            full_name: if full_name.is_empty() { org.clone() } else { full_name },
            phones,
            emails,
            organization: if org.is_empty() { None } else { Some(org) },
        }
    }

    pub fn search_contacts(query: &str, limit: usize) -> Result<Vec<ContactInfo>, OsToolError> {
        let q = query.trim();
        if q.is_empty() {
            return Err(OsToolError::InvalidInput("contact query cannot be empty".to_string()));
        }
        let store = unsafe { CNContactStore::new() };
        ensure_authorized(&store)?;
        let keys = fetch_keys();
        let ns_q = NSString::from_str(q);
        let pred = unsafe { CNContact::predicateForContactsMatchingName(&ns_q) };
        let matches = unsafe { store.unifiedContactsMatchingPredicate_keysToFetch_error(&pred, &keys) }
            .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        let max_items = limit.clamp(1, 25);
        Ok(matches
            .iter()
            .take(max_items)
            .map(|c| contact_to_info(&c))
            .collect())
    }

    pub fn create_contact(input: &CreateContactInput) -> Result<ContactInfo, OsToolError> {
        let given = input.given_name.trim();
        if given.is_empty() {
            return Err(OsToolError::InvalidInput("given_name is required".to_string()));
        }
        let store = unsafe { CNContactStore::new() };
        ensure_authorized(&store)?;
        let contact = unsafe { CNMutableContact::new() };
        unsafe { contact.setGivenName(&NSString::from_str(given)) };
        if let Some(ref fam) = input.family_name {
            unsafe { contact.setFamilyName(&NSString::from_str(fam.trim())) };
        }
        if let Some(ref org) = input.organization {
            unsafe { contact.setOrganizationName(&NSString::from_str(org.trim())) };
        }
        let mut phones_out = Vec::new();
        if let Some(ref phone) = input.phone {
            let clean = phone.trim();
            if !clean.is_empty() {
                phones_out.push(clean.to_string());
                let num = unsafe { CNPhoneNumber::initWithStringValue(CNPhoneNumber::alloc(), &NSString::from_str(clean)) };
                let labeled = unsafe { CNLabeledValue::labeledValueWithLabel_value(None, &*num) };
                let arr = NSArray::from_retained_slice(&[labeled]);
                unsafe { contact.setPhoneNumbers(&arr) };
            }
        }
        let mut emails_out = Vec::new();
        if let Some(ref email) = input.email {
            let clean = email.trim();
            if !clean.is_empty() {
                emails_out.push(clean.to_string());
                let ns_email = NSString::from_str(clean);
                let labeled = unsafe { CNLabeledValue::labeledValueWithLabel_value(None, &*ns_email) };
                let arr = NSArray::from_retained_slice(&[labeled]);
                unsafe { contact.setEmailAddresses(&arr) };
            }
        }
        let save_req = unsafe { CNSaveRequest::new() };
        unsafe { save_req.addContact_toContainerWithIdentifier(&contact, None) };
        unsafe { store.executeSaveRequest_error(&save_req) }
            .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        let full_name = format!(
            "{} {}",
            given,
            input.family_name.as_deref().unwrap_or("")
        )
        .trim()
        .to_string();
        Ok(ContactInfo {
            identifier: unsafe { contact.identifier().to_string() },
            full_name,
            phones: phones_out,
            emails: emails_out,
            organization: input.organization.clone(),
        })
    }

    fn fetch_contact_by_id(
        store: &CNContactStore,
        contact_id: &str,
    ) -> Result<Option<Retained<CNContact>>, OsToolError> {
        let clean_id = contact_id.trim();
        if clean_id.is_empty() {
            return Err(OsToolError::InvalidInput(
                "contact_id cannot be empty".to_string(),
            ));
        }
        ensure_authorized(store)?;
        let keys = fetch_keys();
        let ids = NSArray::from_retained_slice(&[NSString::from_str(clean_id)]);
        let pred = unsafe { CNContact::predicateForContactsWithIdentifiers(&ids) };
        let matches =
            unsafe { store.unifiedContactsMatchingPredicate_keysToFetch_error(&pred, &keys) }
                .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        Ok(matches.firstObject())
    }

    pub fn find_contact_by_id(contact_id: &str) -> Result<Option<ContactInfo>, OsToolError> {
        let store = unsafe { CNContactStore::new() };
        Ok(fetch_contact_by_id(&store, contact_id)?.map(|c| contact_to_info(&c)))
    }

    pub fn update_contact(input: &UpdateContactInput) -> Result<ContactInfo, OsToolError> {
        let has_field = [
            &input.given_name,
            &input.family_name,
            &input.phone,
            &input.email,
            &input.organization,
        ]
        .iter()
        .any(|f| f.as_deref().is_some_and(|v| !v.trim().is_empty()));
        if !has_field {
            return Err(OsToolError::InvalidInput(
                "at least one field (given_name, family_name, phone, email, organization) is required to update a contact".to_string(),
            ));
        }

        let store = unsafe { CNContactStore::new() };
        let target = if let Some(cid) = input
            .contact_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            fetch_contact_by_id(&store, cid)?.ok_or_else(|| {
                OsToolError::Execution(format!("no contact matched contact_id '{cid}'"))
            })?
        } else if let Some(q) = input
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            ensure_authorized(&store)?;
            let keys = fetch_keys();
            let ns_q = NSString::from_str(q);
            let pred = unsafe { CNContact::predicateForContactsMatchingName(&ns_q) };
            let matches =
                unsafe { store.unifiedContactsMatchingPredicate_keysToFetch_error(&pred, &keys) }
                    .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
            let count = matches.len();
            if count == 0 {
                return Err(OsToolError::Execution(format!("no contact matched '{q}'")));
            }
            if count > 1 {
                return Err(OsToolError::Execution(format!(
                    "multiple contacts matched '{q}'; contact_id is required"
                )));
            }
            matches.firstObject().ok_or_else(|| {
                OsToolError::Execution(format!("no contact matched '{q}'"))
            })?
        } else {
            return Err(OsToolError::InvalidInput(
                "contact_id or query is required to update a contact".to_string(),
            ));
        };

        let mutable: Retained<CNMutableContact> = unsafe { msg_send![&target, mutableCopy] };
        if let Some(given) = input
            .given_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            unsafe { mutable.setGivenName(&NSString::from_str(given)) };
        }
        if let Some(fam) = input
            .family_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            unsafe { mutable.setFamilyName(&NSString::from_str(fam)) };
        }
        if let Some(org) = input
            .organization
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            unsafe { mutable.setOrganizationName(&NSString::from_str(org)) };
        }
        // Preserve existing phone numbers/emails and labels (append if not already present)
        // so a `Safe` update_contact never silently wipes multi-value contact entries.
        if let Some(phone) = input
            .phone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let existing = unsafe { mutable.phoneNumbers() };
            let already_has = existing
                .iter()
                .any(|entry| unsafe { entry.value().stringValue().to_string().trim() } == phone);
            if !already_has {
                let mut items: Vec<Retained<CNLabeledValue<CNPhoneNumber>>> =
                    existing.iter().collect();
                let num = unsafe {
                    CNPhoneNumber::initWithStringValue(
                        CNPhoneNumber::alloc(),
                        &NSString::from_str(phone),
                    )
                };
                let labeled = unsafe { CNLabeledValue::labeledValueWithLabel_value(None, &*num) };
                items.push(labeled);
                let arr = NSArray::from_retained_slice(&items);
                unsafe { mutable.setPhoneNumbers(&arr) };
            }
        }
        if let Some(email) = input
            .email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let existing = unsafe { mutable.emailAddresses() };
            let already_has = existing.iter().any(|entry| {
                unsafe { entry.value().to_string() }
                    .trim()
                    .eq_ignore_ascii_case(email)
            });
            if !already_has {
                let mut items: Vec<Retained<CNLabeledValue<NSString>>> =
                    existing.iter().collect();
                let ns_email = NSString::from_str(email);
                let labeled =
                    unsafe { CNLabeledValue::labeledValueWithLabel_value(None, &*ns_email) };
                items.push(labeled);
                let arr = NSArray::from_retained_slice(&items);
                unsafe { mutable.setEmailAddresses(&arr) };
            }
        }
        let save_req = unsafe { CNSaveRequest::new() };
        unsafe { save_req.updateContact(&mutable) };
        unsafe { store.executeSaveRequest_error(&save_req) }
            .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        let refreshed: Retained<CNContact> = unsafe { msg_send![&mutable, copy] };
        Ok(contact_to_info(&refreshed))
    }

    pub fn delete_contact_by_id(contact_id: &str) -> Result<String, OsToolError> {
        let store = unsafe { CNContactStore::new() };
        let target = fetch_contact_by_id(&store, contact_id)?.ok_or_else(|| {
            OsToolError::Execution(format!("no contact matched contact_id '{}'", contact_id.trim()))
        })?;
        let display_name = contact_to_info(&target).full_name;
        let mutable_contact: Retained<CNMutableContact> = unsafe { msg_send![&target, mutableCopy] };
        let save_req = unsafe { CNSaveRequest::new() };
        unsafe { save_req.deleteContact(&mutable_contact) };
        unsafe { store.executeSaveRequest_error(&save_req) }
            .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        Ok(display_name)
    }

    pub fn delete_contact(query: &str) -> Result<String, OsToolError> {
        let q = query.trim();
        if q.is_empty() {
            return Err(OsToolError::InvalidInput("contact query is required to delete".to_string()));
        }
        let store = unsafe { CNContactStore::new() };
        ensure_authorized(&store)?;
        let keys = fetch_keys();
        let pred = unsafe { CNContact::predicateForContactsMatchingName(&NSString::from_str(q)) };
        let matches = unsafe { store.unifiedContactsMatchingPredicate_keysToFetch_error(&pred, &keys) }
            .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        if matches.is_empty() {
            return Err(OsToolError::Execution(format!("no contact matched '{q}'")));
        }
        if matches.len() > 1 {
            return Err(OsToolError::Execution(format!(
                "multiple contacts matched '{q}'; contact_id is required"
            )));
        }
        let target = matches.firstObject().ok_or_else(|| {
            OsToolError::Execution(format!("no contact matched '{q}'"))
        })?;
        let display_name = contact_to_info(&target).full_name;
        let mutable_contact: Retained<CNMutableContact> = unsafe { msg_send![&target, mutableCopy] };
        let save_req = unsafe { CNSaveRequest::new() };
        unsafe { save_req.deleteContact(&mutable_contact) };
        unsafe { store.executeSaveRequest_error(&save_req) }
            .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        Ok(display_name)
    }
}

pub fn validate_mail_message_id(raw: &str) -> Result<i64, OsToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(OsToolError::InvalidInput(
            "message_id cannot be empty".to_string(),
        ));
    }
    trimmed.parse::<i64>().map_err(|_| {
        OsToolError::InvalidInput(format!("invalid Mail message_id '{trimmed}'"))
    })
}

const MAIL_CLEAN_FIELD_HANDLER: &str = r#"
on cleanField(txt)
    set AppleScript's text item delimiters to {tab, return, linefeed}
    set parts to text items of txt
    set AppleScript's text item delimiters to " "
    set joined to parts as string
    set AppleScript's text item delimiters to ""
    return joined
end cleanField"#;

fn mail_script_with_clean_field(body: &str) -> String {
    format!("{body}\n{MAIL_CLEAN_FIELD_HANDLER}")
}

fn parse_mail_tab_rows(raw: &str) -> Vec<EmailSummary> {
    raw.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return None;
            }
            let parts: Vec<&str> = line.splitn(4, '\t').collect();
            match parts.as_slice() {
                [msg_id, sender, date_received, subject] => {
                    let clean_id = msg_id.trim();
                    let clean_date = date_received.trim();
                    Some(EmailSummary {
                        message_id: if clean_id.is_empty() {
                            None
                        } else {
                            Some(clean_id.to_string())
                        },
                        sender: sender.trim().to_string(),
                        subject: subject.trim().to_string(),
                        date_received: if clean_date.is_empty() {
                            None
                        } else {
                            Some(clean_date.to_string())
                        },
                    })
                }
                _ => {
                    let (sender, subject) = line.split_once('\t')?;
                    Some(EmailSummary {
                        message_id: None,
                        sender: sender.trim().to_string(),
                        subject: subject.trim().to_string(),
                        date_received: None,
                    })
                }
            }
        })
        .collect()
}

fn compose_mail(input: &EmailDraftInput, send_immediately: bool) -> Result<String, OsToolError> {
    let to = input.recipient.trim();
    if to.is_empty() {
        return Err(OsToolError::InvalidInput("email recipient is required".to_string()));
    }
    let cc = input.cc.as_deref().unwrap_or("").trim();
    let bcc = input.bcc.as_deref().unwrap_or("").trim();
    let mode = if send_immediately { "send" } else { "draft" };
    let script = r#"on run argv
set toAddr to item 1 of argv
set subj to item 2 of argv
set bodyText to item 3 of argv
set ccAddr to item 4 of argv
set bccAddr to item 5 of argv
set mailMode to item 6 of argv
tell application "Mail"
    if mailMode is "draft" then activate
    set newMsg to make new outgoing message with properties {subject: subj, content: bodyText & "\n\n", visible: (mailMode is "draft")}
    tell newMsg
        make new to recipient at end of to recipients with properties {address: toAddr}
        if ccAddr is not "" then
            make new cc recipient at end of cc recipients with properties {address: ccAddr}
        end if
        if bccAddr is not "" then
            make new bcc recipient at end of bcc recipients with properties {address: bccAddr}
        end if
        if mailMode is "send" then send
    end tell
end tell
end run"#;
    run_osascript(
        script,
        &[to, input.subject.trim(), input.body.trim(), cc, bcc, mode],
        if send_immediately { "send email" } else { "draft email" },
    )?;
    Ok(to.to_string())
}

#[derive(Default)]
pub struct MacOsCommunicationAdapter;

pub(crate) const MESSAGES_SEND_SCRIPT: &str = r#"on run argv
set targetHandle to item 1 of argv
set msgBody to item 2 of argv
set svcHint to item 3 of argv
tell application "Messages"
    if svcHint is "SMS" then
        set targetAccount to 1st account whose service type = SMS
    else if svcHint is "iMessage" then
        set targetAccount to 1st account whose service type = iMessage
    else
        try
            set targetAccount to 1st account whose service type = iMessage
        on error
            set targetAccount to 1st account whose service type = SMS
        end try
    end if
    set targetParticipant to participant targetHandle of targetAccount
    send msgBody to targetParticipant
end tell
end run"#;

impl CommunicationAdapter for MacOsCommunicationAdapter {
    fn search_contacts(&self, query: &str, limit: usize) -> Result<Vec<ContactInfo>, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            contacts_imp::search_contacts(query, limit)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (query, limit);
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn find_contact_by_id(&self, contact_id: &str) -> Result<Option<ContactInfo>, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            contacts_imp::find_contact_by_id(contact_id)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = contact_id;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn create_contact(&self, input: &CreateContactInput) -> Result<ContactInfo, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            contacts_imp::create_contact(input)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = input;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn update_contact(&self, input: &UpdateContactInput) -> Result<ContactInfo, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            contacts_imp::update_contact(input)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = input;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn delete_contact(&self, query: &str) -> Result<String, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            contacts_imp::delete_contact(query)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = query;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn delete_contact_by_id(&self, contact_id: &str) -> Result<String, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            contacts_imp::delete_contact_by_id(contact_id)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = contact_id;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn send_message(
        &self,
        recipient: &str,
        body: &str,
        service: MessageService,
    ) -> Result<String, OsToolError> {
        let to = recipient.trim();
        let text = body.trim();
        if to.is_empty() || text.is_empty() {
            return Err(OsToolError::InvalidInput(
                "recipient and message body are required".to_string(),
            ));
        }
        let svc_hint = match service {
            MessageService::IMessage => "iMessage",
            MessageService::Sms => "SMS",
            MessageService::Auto => "auto",
        };
        run_osascript(MESSAGES_SEND_SCRIPT, &[to, text, svc_hint], "send message via Messages.app")?;
        Ok(to.to_string())
    }

    fn open_chat(&self, recipient: &str, body: Option<&str>) -> Result<String, OsToolError> {
        let url = build_chat_url(recipient, body)?;
        run_checked_command("/usr/bin/open", &["--", &url], "open Messages compose sheet")?;
        Ok(recipient.trim().to_string())
    }

    fn list_unread_emails(&self, limit: usize) -> Result<Vec<EmailSummary>, OsToolError> {
        let max_items = limit.clamp(1, 25).to_string();
        let script = mail_script_with_clean_field(
            r#"on run argv
set maxCount to (item 1 of argv) as integer
set outText to ""
tell application "Mail"
    set idx to 0
    repeat with msg in (messages of inbox whose read status is false)
        set idx to idx + 1
        set msgId to (id of msg) as string
        set msgSender to my cleanField((sender of msg) as string)
        set msgDate to my cleanField(((date received of msg) as string))
        set msgSubj to my cleanField((subject of msg) as string)
        set outText to outText & msgId & "\t" & msgSender & "\t" & msgDate & "\t" & msgSubj & "\n"
        if idx >= maxCount then exit repeat
    end repeat
end tell
return outText
end run"#,
        );
        let out = run_osascript(&script, &[&max_items], "list unread emails")?;
        Ok(parse_mail_tab_rows(&out))
    }

    fn search_emails(&self, query: &str, limit: usize) -> Result<Vec<EmailSummary>, OsToolError> {
        let q = query.trim();
        if q.is_empty() {
            return Err(OsToolError::InvalidInput("search query cannot be empty".to_string()));
        }
        let max_items = limit.clamp(1, 25).to_string();
        let script = mail_script_with_clean_field(
            r#"on run argv
set qText to item 1 of argv
set maxCount to (item 2 of argv) as integer
set outText to ""
tell application "Mail"
    set idx to 0
    repeat with msg in (messages of inbox whose subject contains qText or sender contains qText)
        set idx to idx + 1
        set msgId to (id of msg) as string
        set msgSender to my cleanField((sender of msg) as string)
        set msgDate to my cleanField(((date received of msg) as string))
        set msgSubj to my cleanField((subject of msg) as string)
        set outText to outText & msgId & "\t" & msgSender & "\t" & msgDate & "\t" & msgSubj & "\n"
        if idx >= maxCount then exit repeat
    end repeat
end tell
return outText
end run"#,
        );
        let out = run_osascript(&script, &[q, &max_items], "search emails")?;
        Ok(parse_mail_tab_rows(&out))
    }

    fn find_email_by_id(&self, message_id: &str) -> Result<Option<EmailSummary>, OsToolError> {
        let parsed_id = validate_mail_message_id(message_id)?;
        let id_arg = parsed_id.to_string();
        let script = mail_script_with_clean_field(
            r#"on run argv
set targetId to (item 1 of argv) as integer
tell application "Mail"
    set matchedMsgs to (messages of inbox whose id is targetId)
    if (count of matchedMsgs) is 0 then return ""
    set msg to item 1 of matchedMsgs
    set msgId to (id of msg) as string
    set msgSender to my cleanField((sender of msg) as string)
    set msgDate to my cleanField(((date received of msg) as string))
    set msgSubj to my cleanField((subject of msg) as string)
    return msgId & "\t" & msgSender & "\t" & msgDate & "\t" & msgSubj
end tell
end run"#,
        );
        let out = run_osascript(&script, &[&id_arg], "find email by id")?;
        Ok(parse_mail_tab_rows(&out).into_iter().next())
    }

    fn draft_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError> {
        compose_mail(input, false)
    }

    fn send_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError> {
        compose_mail(input, true)
    }

    fn flag_or_mark_email(
        &self,
        subject_or_sender: &str,
        flag: Option<bool>,
        read: Option<bool>,
    ) -> Result<String, OsToolError> {
        let needle = subject_or_sender.trim();
        if needle.is_empty() {
            return Err(OsToolError::InvalidInput(
                "subject_or_sender is required".to_string(),
            ));
        }
        let flag_arg = match flag {
            Some(true) => "true",
            Some(false) => "false",
            None => "",
        };
        let read_arg = match read {
            Some(true) => "true",
            Some(false) => "false",
            None => "",
        };
        let script = r#"on run argv
set qText to item 1 of argv
set flagArg to item 2 of argv
set readArg to item 3 of argv
tell application "Mail"
    set targetMsg to first message of inbox whose subject contains qText or sender contains qText
    if flagArg is "true" then set flagged status of targetMsg to true
    if flagArg is "false" then set flagged status of targetMsg to false
    if readArg is "true" then set read status of targetMsg to true
    if readArg is "false" then set read status of targetMsg to false
    return subject of targetMsg
end tell
end run"#;
        run_osascript(script, &[needle, flag_arg, read_arg], "update email status")
    }

    fn delete_email(&self, subject_or_sender: &str) -> Result<String, OsToolError> {
        let needle = subject_or_sender.trim();
        if needle.is_empty() {
            return Err(OsToolError::InvalidInput(
                "subject_or_sender is required to delete email".to_string(),
            ));
        }
        let script = r#"on run argv
set qText to item 1 of argv
tell application "Mail"
    set matchedMsgs to (messages of inbox whose subject contains qText or sender contains qText)
    set matchCount to count of matchedMsgs
    if matchCount is 0 then error "no email matched " & qText
    if matchCount > 1 then error "multiple emails matched " & qText & "; message_id is required"
    set targetMsg to item 1 of matchedMsgs
    set subj to subject of targetMsg
    delete targetMsg
    return subj
end tell
end run"#;
        run_osascript(script, &[needle], "delete email")
    }

    fn delete_email_by_id(&self, message_id: &str) -> Result<String, OsToolError> {
        let parsed_id = validate_mail_message_id(message_id)?;
        let id_arg = parsed_id.to_string();
        let script = r#"on run argv
set targetId to (item 1 of argv) as integer
tell application "Mail"
    set matchedMsgs to (messages of inbox whose id is targetId)
    if (count of matchedMsgs) is 0 then error "no email matched message_id " & (targetId as string)
    set targetMsg to item 1 of matchedMsgs
    set subj to subject of targetMsg
    delete targetMsg
    return subj
end tell
end run"#;
        run_osascript(script, &[&id_arg], "delete email by id")
    }

    fn archive_email(&self, subject_or_sender: &str) -> Result<String, OsToolError> {
        let needle = subject_or_sender.trim();
        if needle.is_empty() {
            return Err(OsToolError::InvalidInput(
                "subject_or_sender or message_id is required to archive email".to_string(),
            ));
        }
        run_mail_move_script(MailMatch::Query(needle), None, "archive email")
    }

    fn archive_email_by_id(&self, message_id: &str) -> Result<String, OsToolError> {
        let parsed_id = validate_mail_message_id(message_id)?;
        let id_arg = parsed_id.to_string();
        run_mail_move_script(MailMatch::MessageId(&id_arg), None, "archive email by id")
    }

    fn move_email(
        &self,
        subject_or_sender: &str,
        destination_mailbox: &str,
    ) -> Result<String, OsToolError> {
        let needle = subject_or_sender.trim();
        if needle.is_empty() {
            return Err(OsToolError::InvalidInput(
                "subject_or_sender or message_id is required to move email".to_string(),
            ));
        }
        let dest = validate_mailbox_name(destination_mailbox)?;
        run_mail_move_script(MailMatch::Query(needle), Some(&dest), "move email")
    }

    fn move_email_by_id(
        &self,
        message_id: &str,
        destination_mailbox: &str,
    ) -> Result<String, OsToolError> {
        let parsed_id = validate_mail_message_id(message_id)?;
        let dest = validate_mailbox_name(destination_mailbox)?;
        let id_arg = parsed_id.to_string();
        run_mail_move_script(MailMatch::MessageId(&id_arg), Some(&dest), "move email by id")
    }

    fn place_call(&self, recipient: &str, kind: CallKind) -> Result<String, OsToolError> {
        let url = build_call_url(recipient, kind)?;
        run_checked_command("/usr/bin/open", &["--", &url], "place call via URL scheme")?;
        Ok(recipient.trim().to_string())
    }
}

enum MailMatch<'a> {
    Query(&'a str),
    MessageId(&'a str),
}

fn run_mail_move_script(
    matcher: MailMatch<'_>,
    dest_mailbox: Option<&str>,
    err_ctx: &str,
) -> Result<String, OsToolError> {
    let (match_clause, primary_arg) = match matcher {
        MailMatch::Query(needle) => (
            r#"set qText to item 1 of argv
    set matchedMsgs to (messages of inbox whose subject contains qText or sender contains qText)
    set matchCount to count of matchedMsgs
    if matchCount is 0 then error "no email matched " & qText
    if matchCount > 1 then error "multiple emails matched " & qText & "; message_id is required""#,
            needle,
        ),
        MailMatch::MessageId(id_arg) => (
            r#"set targetId to (item 1 of argv) as integer
    set matchedMsgs to (messages of inbox whose id is targetId)
    if (count of matchedMsgs) is 0 then error "no email matched message_id " & (targetId as string)"#,
            id_arg,
        ),
    };
    if let Some(dest) = dest_mailbox {
        let script = format!(
            r#"on run argv
tell application "Mail"
    {match_clause}
    set destName to item 2 of argv
    set targetMsg to item 1 of matchedMsgs
    set subj to subject of targetMsg
    if exists mailbox destName then
        move targetMsg to mailbox destName
    else
        error "Mail mailbox not found: " & destName
    end if
    return subj
end tell
end run"#
        );
        run_osascript(&script, &[primary_arg, dest], err_ctx)
    } else {
        // Try top-level Archive, then per-account Archive/All Mail/localized Arabic Archive.
        let script = format!(
            r#"on run argv
tell application "Mail"
    {match_clause}
    set targetMsg to item 1 of matchedMsgs
    set subj to subject of targetMsg
    if exists mailbox "Archive" then
        move targetMsg to mailbox "Archive"
        return subj
    end if
    set archiveNames to {{"Archive", "All Mail", "الأرشيف"}}
    repeat with acct in accounts
        repeat with nm in archiveNames
            if exists mailbox (contents of nm) of acct then
                move targetMsg to mailbox (contents of nm) of acct
                return subj
            end if
        end repeat
    end repeat
    error "Mail Archive mailbox not found"
end tell
end run"#
        );
        run_osascript(&script, &[primary_arg], err_ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_scheme_sanitization_blocks_injection_and_formats_calls() {
        assert_eq!(
            build_call_url("+15550100", CallKind::Phone).unwrap(),
            "tel:+15550100"
        );
        assert_eq!(
            build_call_url("alice@example.com", CallKind::FaceTimeAudio).unwrap(),
            "facetime-audio://alice@example.com"
        );
        assert_eq!(
            build_chat_url("+15550100", Some("On my way!")).unwrap(),
            "sms:+15550100&body=On%20my%20way%21"
        );
        assert!(build_call_url("alice?call=1&evil", CallKind::FaceTimeVideo).is_err());
        assert!(build_call_url("alice%3Ffoo=1", CallKind::FaceTimeVideo).is_err());
        assert!(build_call_url("tel:+1234", CallKind::Phone).is_err());
        assert!(build_chat_url("bob\n\r", None).is_err());
    }

    #[test]
    fn contacts_tcc_guard_returns_permission_denied_when_unauthorized() {
        assert!(check_contacts_auth_state(ContactsAuthState::Authorized).is_ok());
        assert!(matches!(
            check_contacts_auth_state(ContactsAuthState::DeniedOrRestricted),
            Err(OsToolError::PermissionDenied(_))
        ));
    }

    #[test]
    fn messages_applescript_uses_account_not_legacy_service_object() {
        assert!(MESSAGES_SEND_SCRIPT.contains("1st account whose service type = SMS"));
        assert!(MESSAGES_SEND_SCRIPT.contains("1st account whose service type = iMessage"));
        assert!(!MESSAGES_SEND_SCRIPT.contains("first service whose"));
    }

    #[test]
    fn parse_mail_tab_rows_and_message_id_validation() {
        let parsed = parse_mail_tab_rows(
            "4201\tAlice <alice@example.com>\tDec 18, 2026\tQ4 Invoice\n\
             legacy@example.com\tLegacy Subject\n",
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].message_id.as_deref(), Some("4201"));
        assert_eq!(parsed[0].sender, "Alice <alice@example.com>");
        assert_eq!(parsed[0].date_received.as_deref(), Some("Dec 18, 2026"));
        assert_eq!(parsed[0].subject, "Q4 Invoice");
        assert_eq!(parsed[1].message_id, None);
        assert_eq!(parsed[1].sender, "legacy@example.com");
        assert_eq!(parsed[1].subject, "Legacy Subject");

        assert_eq!(validate_mail_message_id(" 4201 ").unwrap(), 4201);
        assert!(validate_mail_message_id("").is_err());
        assert!(validate_mail_message_id("4201; delete").is_err());
    }

    #[test]
    fn mailbox_validation_and_trash_detection() {
        assert_eq!(validate_mailbox_name("  Archive  ").unwrap(), "Archive");
        assert!(validate_mailbox_name("   ").is_err());
        assert!(validate_mailbox_name("Work\nDelete").is_err());

        assert!(is_trash_mailbox_name("Trash"));
        assert!(is_trash_mailbox_name("Deleted Items"));
        assert!(is_trash_mailbox_name("Junk"));
        assert!(is_trash_mailbox_name("Junk Mail"));
        assert!(is_trash_mailbox_name("Spam Folder"));
        assert!(is_trash_mailbox_name("Recycle Bin"));
        assert!(is_trash_mailbox_name("My Bin"));
        assert!(is_trash_mailbox_name("سلة المهملات"));
        assert!(is_trash_mailbox_name("البريد المزعج"));
        assert!(is_trash_mailbox_name("Corbeille"));
        assert!(is_trash_mailbox_name("Papierkorb"));
        assert!(is_trash_mailbox_name("ゴミ箱"));
        assert!(!is_trash_mailbox_name("Cabinet"));
        assert!(!is_trash_mailbox_name("Combine"));
        assert!(!is_trash_mailbox_name("Archive"));
        assert!(!is_trash_mailbox_name("Projects"));
    }
}
