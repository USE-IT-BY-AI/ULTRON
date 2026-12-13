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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageService {
    Auto,
    IMessage,
    Sms,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailSummary {
    pub subject: String,
    pub sender: String,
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
    fn create_contact(&self, input: &CreateContactInput) -> Result<ContactInfo, OsToolError>;
    fn delete_contact(&self, query: &str) -> Result<String, OsToolError>;
    fn send_message(
        &self,
        recipient: &str,
        body: &str,
        service: MessageService,
    ) -> Result<String, OsToolError>;
    fn open_chat(&self, recipient: &str, body: Option<&str>) -> Result<String, OsToolError>;
    fn list_unread_emails(&self, limit: usize) -> Result<Vec<EmailSummary>, OsToolError>;
    fn search_emails(&self, query: &str, limit: usize) -> Result<Vec<EmailSummary>, OsToolError>;
    fn draft_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError>;
    fn send_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError>;
    fn flag_or_mark_email(
        &self,
        subject_or_sender: &str,
        flag: Option<bool>,
        read: Option<bool>,
    ) -> Result<String, OsToolError>;
    fn delete_email(&self, subject_or_sender: &str) -> Result<String, OsToolError>;
    fn place_call(&self, recipient: &str, kind: CallKind) -> Result<String, OsToolError>;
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
        let first = matches.firstObject().ok_or_else(|| {
            OsToolError::Execution(format!("no contact matched '{q}'"))
        })?;
        let display_name = contact_to_info(&first).full_name;
        let mutable_contact: Retained<CNMutableContact> = unsafe { msg_send![&first, mutableCopy] };
        let save_req = unsafe { CNSaveRequest::new() };
        unsafe { save_req.deleteContact(&mutable_contact) };
        unsafe { store.executeSaveRequest_error(&save_req) }
            .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        Ok(display_name)
    }
}

fn parse_mail_tab_rows(raw: &str) -> Vec<EmailSummary> {
    raw.lines()
        .filter_map(|line| {
            let (sender, subject) = line.split_once('\t')?;
            Some(EmailSummary {
                sender: sender.trim().to_string(),
                subject: subject.trim().to_string(),
            })
        })
        .collect()
}

#[derive(Default)]
pub struct MacOsCommunicationAdapter;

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
        let script = r#"on run argv
set targetHandle to item 1 of argv
set msgBody to item 2 of argv
set svcHint to item 3 of argv
tell application "Messages"
    if svcHint is "SMS" then
        set targetService to first service whose service type = SMS
    else if svcHint is "iMessage" then
        set targetService to first service whose service type = iMessage
    else
        set targetService to 1st account whose service type = iMessage
    end if
    set targetParticipant to participant targetHandle of targetService
    send msgBody to targetParticipant
end tell
end run"#;
        run_osascript(script, &[to, text, svc_hint], "send message via Messages.app")?;
        Ok(to.to_string())
    }

    fn open_chat(&self, recipient: &str, body: Option<&str>) -> Result<String, OsToolError> {
        let url = build_chat_url(recipient, body)?;
        run_checked_command("/usr/bin/open", &["--", &url], "open Messages compose sheet")?;
        Ok(recipient.trim().to_string())
    }

    fn list_unread_emails(&self, limit: usize) -> Result<Vec<EmailSummary>, OsToolError> {
        let max_items = limit.clamp(1, 25).to_string();
        let script = r#"on run argv
set maxCount to (item 1 of argv) as integer
set outText to ""
tell application "Mail"
    set idx to 0
    repeat with msg in (messages of inbox whose read status is false)
        set idx to idx + 1
        set outText to outText & (sender of msg) & "\t" & (subject of msg) & "\n"
        if idx >= maxCount then exit repeat
    end repeat
end tell
return outText
end run"#;
        let out = run_osascript(script, &[&max_items], "list unread emails")?;
        Ok(parse_mail_tab_rows(&out))
    }

    fn search_emails(&self, query: &str, limit: usize) -> Result<Vec<EmailSummary>, OsToolError> {
        let q = query.trim();
        if q.is_empty() {
            return Err(OsToolError::InvalidInput("search query cannot be empty".to_string()));
        }
        let max_items = limit.clamp(1, 25).to_string();
        let script = r#"on run argv
set qText to item 1 of argv
set maxCount to (item 2 of argv) as integer
set outText to ""
tell application "Mail"
    set idx to 0
    repeat with msg in (messages of inbox whose subject contains qText or sender contains qText)
        set idx to idx + 1
        set outText to outText & (sender of msg) & "\t" & (subject of msg) & "\n"
        if idx >= maxCount then exit repeat
    end repeat
end tell
return outText
end run"#;
        let out = run_osascript(script, &[q, &max_items], "search emails")?;
        Ok(parse_mail_tab_rows(&out))
    }

    fn draft_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError> {
        let to = input.recipient.trim();
        if to.is_empty() {
            return Err(OsToolError::InvalidInput("email recipient is required".to_string()));
        }
        let cc = input.cc.as_deref().unwrap_or("").trim();
        let bcc = input.bcc.as_deref().unwrap_or("").trim();
        let script = r#"on run argv
set toAddr to item 1 of argv
set subj to item 2 of argv
set bodyText to item 3 of argv
set ccAddr to item 4 of argv
set bccAddr to item 5 of argv
tell application "Mail"
    activate
    set newMsg to make new outgoing message with properties {subject: subj, content: bodyText & "\n\n", visible: true}
    tell newMsg
        make new to recipient at end of to recipients with properties {address: toAddr}
        if ccAddr is not "" then
            make new cc recipient at end of cc recipients with properties {address: ccAddr}
        end if
        if bccAddr is not "" then
            make new bcc recipient at end of bcc recipients with properties {address: bccAddr}
        end if
    end tell
end tell
end run"#;
        run_osascript(
            script,
            &[to, input.subject.trim(), input.body.trim(), cc, bcc],
            "draft email",
        )?;
        Ok(to.to_string())
    }

    fn send_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError> {
        let to = input.recipient.trim();
        if to.is_empty() {
            return Err(OsToolError::InvalidInput("email recipient is required".to_string()));
        }
        let cc = input.cc.as_deref().unwrap_or("").trim();
        let bcc = input.bcc.as_deref().unwrap_or("").trim();
        let script = r#"on run argv
set toAddr to item 1 of argv
set subj to item 2 of argv
set bodyText to item 3 of argv
set ccAddr to item 4 of argv
set bccAddr to item 5 of argv
tell application "Mail"
    set newMsg to make new outgoing message with properties {subject: subj, content: bodyText & "\n\n", visible: false}
    tell newMsg
        make new to recipient at end of to recipients with properties {address: toAddr}
        if ccAddr is not "" then
            make new cc recipient at end of cc recipients with properties {address: ccAddr}
        end if
        if bccAddr is not "" then
            make new bcc recipient at end of bcc recipients with properties {address: bccAddr}
        end if
        send
    end tell
end tell
end run"#;
        run_osascript(
            script,
            &[to, input.subject.trim(), input.body.trim(), cc, bcc],
            "send email",
        )?;
        Ok(to.to_string())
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
    set targetMsg to first message of inbox whose subject contains qText or sender contains qText
    set subj to subject of targetMsg
    delete targetMsg
    return subj
end tell
end run"#;
        run_osascript(script, &[needle], "delete email")
    }

    fn place_call(&self, recipient: &str, kind: CallKind) -> Result<String, OsToolError> {
        let url = build_call_url(recipient, kind)?;
        run_checked_command("/usr/bin/open", &["--", &url], "place call via URL scheme")?;
        Ok(recipient.trim().to_string())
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
}
