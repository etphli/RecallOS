use crate::{
    encode, id, now, require_text, storage::json_column, AccessEvent, Client, ClientInput,
    ConnectorStatus, ConnectorStatusInput, Domain, Error, IssuedClient, Result, Store, WritePolicy,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use sha2::{Digest, Sha256};

const CLIENT_COLUMNS: &str = "id,name,allowed_domains_json,write_policy,is_admin,last_seen_at";
const DOMAIN_COLUMNS: &str = "id,display_name,color,default_ai_readable";

#[derive(Debug)]
pub(crate) struct Scope {
    pub(crate) json: String,
}

impl Scope {
    pub(crate) fn select(grants: &[String], requested: Option<&[String]>) -> Result<Self> {
        let domains = requested.unwrap_or(grants);
        if domains.iter().any(|domain| !grants.contains(domain)) {
            return Err(Error::Forbidden(
                "Requested domain is outside the caller's grants",
            ));
        }
        Ok(Self {
            json: encode(&domains)?,
        })
    }
}

impl Client {
    pub fn require_admin(&self) -> Result<()> {
        if self.is_admin {
            Ok(())
        } else {
            Err(Error::Forbidden("Administrator access required"))
        }
    }

    pub fn require_writer(&self) -> Result<()> {
        if self.write_policy == WritePolicy::None {
            return Err(Error::Forbidden("Client has no write permission"));
        }
        Ok(())
    }

    pub fn require_auto_writer(&self) -> Result<()> {
        if self.write_policy != WritePolicy::AutoWithUndo {
            return Err(Error::Forbidden(
                "Client does not have permission to apply changes",
            ));
        }
        Ok(())
    }
}

fn client_row(row: &Row<'_>) -> rusqlite::Result<Client> {
    let policy: String = row.get(3)?;
    Ok(Client {
        id: row.get(0)?,
        name: row.get(1)?,
        allowed_domains: json_column(row, 2)?,
        write_policy: match policy.as_str() {
            "auto_with_undo" => WritePolicy::AutoWithUndo,
            "propose_only" => WritePolicy::ProposeOnly,
            _ => WritePolicy::None,
        },
        is_admin: row.get(4)?,
        last_seen_at: row.get(5)?,
    })
}

fn policy_name(policy: WritePolicy) -> &'static str {
    match policy {
        WritePolicy::None => "none",
        WritePolicy::ProposeOnly => "propose_only",
        WritePolicy::AutoWithUndo => "auto_with_undo",
    }
}

fn domain_row(row: &Row<'_>) -> rusqlite::Result<Domain> {
    Ok(Domain {
        id: row.get(0)?,
        display_name: row.get(1)?,
        color: row.get(2)?,
        default_ai_readable: row.get(3)?,
    })
}

fn hash_token(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

fn new_token() -> String {
    format!(
        "rcl_{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

fn replace_token(db: &Connection, client: Client) -> Result<IssuedClient> {
    let token = new_token();
    db.execute(
        "UPDATE api_clients SET token_hash=?1 WHERE id=?2",
        params![hash_token(&token), client.id],
    )?;
    Ok(IssuedClient { client, token })
}

fn validate_domains(db: &Connection, domains: &[String]) -> Result<()> {
    let mut check = db.prepare("SELECT 1 FROM domains WHERE id=?1")?;
    for domain in domains {
        if !check.exists([domain])? {
            return Err(Error::Invalid("Unknown domain"));
        }
    }
    Ok(())
}

fn manageable(db: &Connection, admin: &Client, client_id: &str) -> Result<Client> {
    let scope = Scope::select(&admin.allowed_domains, None)?;
    db.query_row(
        &format!(
            "SELECT {CLIENT_COLUMNS} FROM api_clients c WHERE id=?1 AND NOT is_admin
         AND NOT EXISTS (SELECT 1 FROM json_each(c.allowed_domains_json) grant
                         WHERE grant.value NOT IN (SELECT value FROM json_each(?2)))"
        ),
        params![client_id, scope.json],
        client_row,
    )
    .optional()?
    .ok_or(Error::NotFound("Client not found"))
}

pub(crate) fn client_by_id(db: &Connection, client_id: &str) -> Result<Client> {
    db.query_row(
        &format!("SELECT {CLIENT_COLUMNS} FROM api_clients WHERE id=?1"),
        [client_id],
        client_row,
    )
    .optional()?
    .ok_or(Error::Unauthorized)
}

impl Store {
    pub fn authenticate(&self, token: &str) -> Result<Client> {
        if token.len() != 68 || !token.starts_with("rcl_") {
            return Err(Error::Unauthorized);
        }
        self.db
            .query_row(
                &format!("SELECT {CLIENT_COLUMNS} FROM api_clients WHERE token_hash=?1"),
                [hash_token(token)],
                client_row,
            )
            .optional()?
            .ok_or(Error::Unauthorized)
    }

    pub fn client_by_id(&self, client_id: &str) -> Result<Client> {
        client_by_id(&self.db, client_id)
    }

    pub fn domains(&self, grants: &[String]) -> Result<Vec<Domain>> {
        let scope = Scope::select(grants, None)?;
        let mut statement = self.db.prepare(&format!(
            "SELECT {DOMAIN_COLUMNS} FROM domains
             WHERE id IN (SELECT value FROM json_each(?1)) ORDER BY id"
        ))?;
        let rows = statement.query_map([scope.json], domain_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_domain(&mut self, admin: &Client, domain: Domain) -> Result<Domain> {
        admin.require_admin()?;
        if domain.id.is_empty()
            || domain.id.len() > 64
            || !domain
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(Error::Invalid(
                "Domain ID must contain lowercase letters, digits, hyphens or underscores",
            ));
        }
        require_text(&domain.display_name, 160, "Invalid domain display name")?;
        if domain.color.len() != 7
            || !domain.color.starts_with('#')
            || !domain.color.as_bytes()[1..]
                .iter()
                .all(u8::is_ascii_hexdigit)
        {
            return Err(Error::Invalid("Domain color must be a six-digit hex color"));
        }
        let tx = self.transaction()?;
        if tx.execute(
            "INSERT INTO domains VALUES (?1,?2,?3,?4) ON CONFLICT(id) DO NOTHING",
            params![
                domain.id,
                domain.display_name,
                domain.color,
                domain.default_ai_readable
            ],
        )? == 0
        {
            return Err(Error::Conflict("Domain already exists"));
        }
        tx.execute(
            "UPDATE api_clients SET allowed_domains_json=json_insert(allowed_domains_json,'$[#]',?1)
             WHERE id=?2",
            params![domain.id, admin.id],
        )?;
        tx.commit()?;
        Ok(domain)
    }

    pub fn issue_local_client(
        &mut self,
        name: String,
        domains: Option<Vec<String>>,
        policy: WritePolicy,
        is_admin: bool,
    ) -> Result<IssuedClient> {
        let domains = match domains {
            Some(domains) => domains,
            None => {
                let mut statement = self.db.prepare("SELECT id FROM domains ORDER BY id")?;
                let rows = statement.query_map([], |row| row.get(0))?;
                rows.collect::<rusqlite::Result<_>>()?
            }
        };
        self.issue_client(
            ClientInput {
                name,
                allowed_domains: domains,
                write_policy: policy,
            },
            is_admin,
        )
    }

    pub fn create_client(&mut self, admin: &Client, input: ClientInput) -> Result<IssuedClient> {
        admin.require_admin()?;
        Scope::select(&admin.allowed_domains, Some(&input.allowed_domains))?;
        self.issue_client(input, false)
    }

    fn issue_client(&mut self, mut input: ClientInput, is_admin: bool) -> Result<IssuedClient> {
        require_text(&input.name, 160, "Invalid client name")?;
        input.allowed_domains.sort();
        input.allowed_domains.dedup();
        let token = new_token();
        let client = Client {
            id: id(),
            name: input.name,
            allowed_domains: input.allowed_domains,
            write_policy: input.write_policy,
            is_admin,
            last_seen_at: None,
        };
        let tx = self.transaction()?;
        validate_domains(&tx, &client.allowed_domains)?;
        tx.execute(
            "INSERT INTO api_clients VALUES (?1,?2,?3,?4,?5,?6,NULL)",
            params![
                client.id,
                client.name,
                hash_token(&token),
                encode(&client.allowed_domains)?,
                policy_name(client.write_policy),
                client.is_admin
            ],
        )?;
        tx.commit()?;
        Ok(IssuedClient { client, token })
    }

    pub fn list_clients(&self, admin: &Client) -> Result<Vec<Client>> {
        admin.require_admin()?;
        let scope = Scope::select(&admin.allowed_domains, None)?;
        let mut statement = self.db.prepare(&format!(
            "SELECT {CLIENT_COLUMNS} FROM api_clients c WHERE (id=?2 OR NOT is_admin)
             AND NOT EXISTS (SELECT 1 FROM json_each(c.allowed_domains_json) grant
                             WHERE grant.value NOT IN (SELECT value FROM json_each(?1)))
             ORDER BY name,id"
        ))?;
        let rows = statement.query_map(params![scope.json, admin.id], client_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn update_client(
        &mut self,
        admin: &Client,
        client_id: &str,
        mut input: ClientInput,
    ) -> Result<Client> {
        admin.require_admin()?;
        require_text(&input.name, 160, "Invalid client name")?;
        Scope::select(&admin.allowed_domains, Some(&input.allowed_domains))?;
        input.allowed_domains.sort();
        input.allowed_domains.dedup();
        let tx = self.transaction()?;
        let prior = manageable(&tx, admin, client_id)?;
        tx.execute(
            "UPDATE api_clients SET name=?1, allowed_domains_json=?2, write_policy=?3 WHERE id=?4",
            params![
                input.name,
                encode(&input.allowed_domains)?,
                policy_name(input.write_policy),
                client_id
            ],
        )?;
        tx.commit()?;
        Ok(Client {
            name: input.name,
            allowed_domains: input.allowed_domains,
            write_policy: input.write_policy,
            ..prior
        })
    }

    pub fn delete_client(&mut self, admin: &Client, client_id: &str) -> Result<()> {
        admin.require_admin()?;
        let tx = self.transaction()?;
        manageable(&tx, admin, client_id)?;
        tx.execute("DELETE FROM api_clients WHERE id=?1", [client_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn rotate_client(&mut self, admin: &Client, client_id: &str) -> Result<IssuedClient> {
        self.rotate_client_with(admin, client_id, |_| Ok(()))
    }

    pub fn rotate_client_with<E: From<Error>>(
        &mut self,
        admin: &Client,
        client_id: &str,
        persist: impl FnOnce(&str) -> std::result::Result<(), E>,
    ) -> std::result::Result<IssuedClient, E> {
        admin.require_admin()?;
        let tx = self.transaction()?;
        let client = manageable(&tx, admin, client_id)?;
        let issued = replace_token(&tx, client)?;
        persist(&issued.token)?;
        tx.commit().map_err(Error::from)?;
        Ok(issued)
    }

    pub fn rotate_local_client(&mut self, client_id: &str) -> Result<IssuedClient> {
        let tx = self.transaction()?;
        let client = tx
            .query_row(
                &format!("SELECT {CLIENT_COLUMNS} FROM api_clients WHERE id=?1"),
                [client_id],
                client_row,
            )
            .optional()?
            .ok_or(Error::NotFound("Client not found"))?;
        let issued = replace_token(&tx, client)?;
        tx.commit()?;
        Ok(issued)
    }

    pub fn revoke_local_client(&mut self, client_id: &str) -> Result<()> {
        if self
            .db
            .execute("DELETE FROM api_clients WHERE id=?1", [client_id])?
            == 0
        {
            return Err(Error::NotFound("Client not found"));
        }
        Ok(())
    }

    pub fn begin_access(&mut self, client: &Client, endpoint: &str) -> Result<String> {
        let event = id();
        let time = now();
        let tx = self.transaction()?;
        tx.execute(
            "UPDATE api_clients SET last_seen_at=?1 WHERE id=?2",
            params![time, client.id],
        )?;
        tx.execute(
            "INSERT INTO ai_access_log
             (id,client_id,tool_or_endpoint,query_summary,domains_json,timestamp,status)
             VALUES (?1,?2,?3,?3,?4,?5,0)",
            params![
                event,
                client.id,
                endpoint,
                encode(&client.allowed_domains)?,
                time
            ],
        )?;
        tx.commit()?;
        Ok(event)
    }

    pub fn finish_access(
        &mut self,
        event: &str,
        domains: &[String],
        nodes: &[String],
        status: u16,
    ) -> Result<()> {
        self.db.execute(
            "UPDATE ai_access_log SET domains_json=?1, returned_nodes_json=?2, status=?3 WHERE id=?4",
            params![encode(&domains)?, encode(&nodes)?, status, event],
        )?;
        Ok(())
    }

    pub fn access_audit(&self, admin: &Client, limit: usize) -> Result<Vec<AccessEvent>> {
        admin.require_admin()?;
        let scope = Scope::select(&admin.allowed_domains, None)?;
        let mut statement = self.db.prepare(
            "SELECT id,client_id,tool_or_endpoint,query_summary,domains_json,returned_nodes_json,timestamp,status
             FROM ai_access_log a
             WHERE NOT EXISTS (SELECT 1 FROM json_each(a.domains_json) event_domain
                               WHERE event_domain.value NOT IN (SELECT value FROM json_each(?1)))
             ORDER BY timestamp DESC,id DESC LIMIT ?2"
        )?;
        let rows = statement.query_map(params![scope.json, limit.clamp(1, 500)], |row| {
            Ok(AccessEvent {
                id: row.get(0)?,
                client_id: row.get(1)?,
                tool_or_endpoint: row.get(2)?,
                query_summary: row.get(3)?,
                domains_accessed: json_column(row, 4)?,
                returned_node_ids: json_column(row, 5)?,
                timestamp: row.get(6)?,
                status: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn connector_status(&self, grants: &[String]) -> Result<Vec<ConnectorStatus>> {
        let scope = Scope::select(grants, None)?;
        let mut statement = self.db.prepare(
            "SELECT connector,domain_id,status,updated_at,message FROM connector_configs
             WHERE domain_id IN (SELECT value FROM json_each(?1)) ORDER BY connector,domain_id",
        )?;
        let rows = statement.query_map([scope.json], |row| {
            Ok(ConnectorStatus {
                connector: row.get(0)?,
                domain_id: row.get(1)?,
                status: json_column(row, 2)?,
                updated_at: row.get(3)?,
                message: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_connector_status(
        &mut self,
        client: &Client,
        connector: String,
        status: ConnectorStatusInput,
    ) -> Result<ConnectorStatus> {
        client.require_auto_writer()?;
        Scope::select(
            &client.allowed_domains,
            Some(std::slice::from_ref(&status.domain_id)),
        )?;
        require_text(&connector, 80, "Invalid connector name")?;
        if status
            .message
            .as_ref()
            .is_some_and(|message| message.len() > 2048)
        {
            return Err(Error::Invalid(
                "Connector status message exceeds 2048 bytes",
            ));
        }
        let updated_at = now();
        self.db.execute(
            "INSERT INTO connector_configs VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT(connector,domain_id) DO UPDATE SET status=excluded.status,
             message=excluded.message,updated_at=excluded.updated_at",
            params![
                connector,
                status.domain_id,
                encode(&status.status)?,
                status.message,
                updated_at
            ],
        )?;
        Ok(ConnectorStatus {
            connector,
            domain_id: status.domain_id,
            status: status.status,
            updated_at,
            message: status.message,
        })
    }
}
