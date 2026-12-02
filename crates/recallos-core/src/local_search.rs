use rusqlite::{functions::FunctionFlags, Connection};
use std::collections::HashSet;

const MAX_DOCUMENT_TERMS: usize = 128;
const MAX_QUERY_TERMS: usize = 32;

// Each distinct canonical term is one nonzero component of a binary vector.
// This vocabulary and tokenization belong to local_search_v1. Changes to
// either require rebuilding the derived index.
fn terms(text: &str, limit: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty() && word.chars().take(49).count() <= 48)
        .filter_map(|word| {
            let word = word.to_lowercase();
            let canonical = match word.as_str() {
                "a" | "an" | "and" | "are" | "as" | "at" | "be" | "by" | "for" | "from" | "had"
                | "has" | "have" | "how" | "in" | "is" | "it" | "of" | "on" | "or" | "that"
                | "the" | "their" | "this" | "to" | "was" | "were" | "what" | "when" | "where"
                | "who" | "will" | "with" => return None,
                "appointment" | "appointments" | "booking" | "bookings" => "appointment",
                "automobile" | "automobiles" | "car" | "cars" | "vehicle" | "vehicles" => "car",
                "bicycle" | "bicycles" | "bike" | "bikes" => "bicycle",
                "bursary" | "bursaries" | "scholarship" | "scholarships" => "scholarship",
                "cancel" | "canceled" | "cancelled" | "cancellation" => "cancel",
                "childcare" | "daycare" | "preschool" => "childcare",
                "doctor" | "doctors" | "physician" | "physicians" => "doctor",
                "exam" | "exams" | "examination" | "examinations" => "exam",
                "flight" | "flights" | "airfare" | "airfares" => "flight",
                "holiday" | "holidays" | "vacation" | "vacations" => "holiday",
                "invoice" | "invoices" | "bill" | "bills" => "invoice",
                "medicine" | "medicines" | "medication" | "medications" => "medication",
                "photo" | "photos" | "photograph" | "photographs" => "photo",
                "rent" | "rental" | "rentals" | "lease" | "leases" => "rent",
                "repair" | "repairs" | "fix" | "fixes" => "repair",
                "reschedule" | "rescheduled" | "rebook" | "rebooked" => "reschedule",
                "resume" | "resumes" | "résumé" | "résumés" | "cv" => "resume",
                "reimburse" | "reimbursed" | "reimbursement" | "reimbursements" => "reimburse",
                "shipment" | "shipments" | "delivery" | "deliveries" => "delivery",
                _ => &word,
            };
            seen.insert(canonical.to_owned())
                .then(|| canonical.to_owned())
        })
        .take(limit)
        .collect()
}

pub(crate) fn query(text: &str) -> (String, usize) {
    let terms = terms(text, MAX_QUERY_TERMS);
    // The terms contain no ASCII punctuation, even after Unicode lowercasing.
    // Each becomes one quoted token under SQLite's ASCII tokenizer.
    let filter = terms
        .iter()
        .map(|term| format!("\"{term}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    (filter, terms.len())
}

pub(crate) fn register_functions(db: &Connection) -> rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    db.create_scalar_function("local_terms_v1", 1, flags, |ctx| {
        Ok(terms(&ctx.get::<String>(0)?, MAX_DOCUMENT_TERMS).join(" "))
    })?;
    db.create_scalar_function("local_cosine_v1", 2, flags, |ctx| {
        let query_terms = ctx.get::<f64>(0)?;
        let marked_terms = ctx.get::<String>(1)?;
        // FTS highlight adds brackets around each matching term. The stored
        // vector has no brackets and exactly one space between distinct terms.
        let mut document_terms = 1;
        let mut shared_terms = 0;
        for byte in marked_terms.bytes() {
            document_terms += usize::from(byte == b' ');
            shared_terms += usize::from(byte == b'[');
        }
        Ok(shared_terms as f64 / (query_terms * document_terms as f64).sqrt())
    })?;
    Ok(())
}
