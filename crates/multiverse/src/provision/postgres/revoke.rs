//! The SQL that takes away the logins, memberships and grants that no need
//! names, and ends the sessions of the roles that lost them. It drops no
//! role.

use std::fmt::Write as _;

use super::maintenance::MAINTENANCE;
use super::{LOCK_TRIES, LOCK_WAIT, NOT_CONCURRENT, PostgresSpec};
use crate::service::native::postgres::{GROUP_PREFIX, RESERVED_ROLE_PREFIX, group, literal};

/// How long the provisioning waits, in all, for the sessions it ends at
/// once to exit.
const TERMINATE_MILLISECONDS: u32 = 5_000;

/// The table in the maintenance database `postgres` that holds each login
/// role that lost access in a run, until every session of it has ended.
const LOST: &str = "public.mxv_lost_roles";

/// The statement that selects the revocation of PUBLIC's CONNECT and
/// TEMPORARY on every database.
const PUBLIC: &str = "SELECT format('REVOKE CONNECT, TEMPORARY ON DATABASE %I FROM PUBLIC', datname) FROM pg_database";

impl PostgresSpec {
    /// Appends the SQL that takes away every access that [`Self::logins`]
    /// does not pair, before anything is created or granted. The logins of
    /// [`Self::maintenance`] are paired with [`MAINTENANCE`] too, so a run
    /// ends none of their sessions there while they keep that access.
    ///
    /// It first refuses a [`LOST`] that a role other than the superuser
    /// owns, which could run code as the superuser when the run writes to
    /// it. In one transaction, so that a failure revokes nothing, it
    /// records in [`LOST`] each login role that loses something in this
    /// run: a membership of a group role that the pairs do not name, its
    /// login, or CONNECT or TEMPORARY that it holds directly on a database
    /// it is not paired with. [`Self::locked`] then ends the sessions that
    /// [`Self::sessions`] names and makes the first change of every row the
    /// transaction changes: it revokes each membership and login and
    /// PUBLIC's access to every database. A session that opens later waits
    /// for the transaction, so it cannot hold a lock that a revocation
    /// waits for. The grants that [`Self::revoke_grants`] names are revoked
    /// next. After the commit it ends those sessions again, revokes the
    /// grants again in a second transaction that takes its locks the same
    /// way, so nothing that a session granted before it ended survives,
    /// and ends the sessions a third time. It empties [`LOST`] only when
    /// every session it ended has exited; otherwise it logs one warning
    /// that names how many have not and keeps the table. The table is a
    /// real one, so a run that dies after the commit, or that leaves a
    /// session running, leaves the next run to end those roles' sessions.
    /// Every role of the cluster other than the superuser and PostgreSQL's
    /// own is one that provisioning made, and none is dropped.
    pub(super) fn revoke_stale(&self, sql: &mut String) {
        let pairs = |name: fn(&str) -> String| -> Vec<String> {
            self.logins
                .iter()
                .flat_map(|(role, databases)| {
                    databases.iter().map(move |database| {
                        format!("({}, {})", literal(role), literal(&name(database)))
                    })
                })
                .collect()
        };
        let values = |pairs: &[String]| format!("(VALUES {})", pairs.join(", "));
        let groups = values(&pairs(group));
        let mut databases = pairs(str::to_owned);
        databases.extend(
            self.maintenance
                .keys()
                .map(|role| format!("({}, {})", literal(role), literal(MAINTENANCE))),
        );
        let databases = values(&databases);
        let _ = writeln!(
            sql,
            "CREATE TABLE IF NOT EXISTS {LOST} (rolname name NOT NULL);\nDO $mxv$ BEGIN IF EXISTS (SELECT FROM pg_class WHERE oid = '{LOST}'::regclass AND (relkind <> 'r' OR relowner <> (SELECT oid FROM pg_roles WHERE rolname = current_user))) THEN RAISE EXCEPTION 'the table {LOST} of the postgres database belongs to the role %, and not to the superuser, so provisioning does not write to it; drop it as the superuser and run up again', (SELECT relowner::regrole FROM pg_class WHERE oid = '{LOST}'::regclass); END IF; END $mxv$;\nBEGIN;"
        );
        let memberships = format!(
            "FROM pg_auth_members a JOIN pg_roles g ON g.oid = a.roleid JOIN pg_roles m ON m.oid = a.member WHERE left(g.rolname, {}) = {} AND (m.rolname, g.rolname) NOT IN {groups}",
            GROUP_PREFIX.len(),
            literal(GROUP_PREFIX),
        );
        let logins: Vec<String> = self.logins.keys().map(|role| literal(role)).collect();
        let logins = format!(
            "FROM pg_roles WHERE rolcanlogin AND NOT rolsuper AND left(rolname, {}) <> {} AND rolname NOT IN ({})",
            RESERVED_ROLE_PREFIX.len(),
            literal(RESERVED_ROLE_PREFIX),
            logins.join(", ")
        );
        let direct = direct_grants(&format!("AND (r.rolname, d.datname) NOT IN {databases}"));
        let _ = writeln!(sql, "INSERT INTO {LOST} SELECT m.rolname {memberships};");
        let _ = writeln!(sql, "INSERT INTO {LOST} SELECT rolname {logins};");
        let _ = writeln!(sql, "INSERT INTO {LOST} SELECT r.rolname {direct};");
        let sessions = Self::sessions(&databases);
        Self::locked(
            sql,
            &sessions,
            &format!(
                "SELECT format('REVOKE %I FROM %I', g.rolname, m.rolname) {memberships} UNION ALL SELECT format('ALTER ROLE %I NOLOGIN', rolname) {logins} UNION ALL {PUBLIC}"
            ),
        );
        Self::revoke_grants(sql, &direct);
        sql.push_str("COMMIT;\n");
        Self::terminate(sql, &sessions, "");
        sql.push_str("BEGIN;\n");
        Self::locked(sql, &sessions, PUBLIC);
        Self::revoke_grants(sql, &direct);
        sql.push_str("COMMIT;\n");
        Self::terminate(
            sql,
            &sessions,
            &format!(
                " IF remaining = 0 THEN DELETE FROM {LOST}; ELSE RAISE WARNING '% sessions that provisioning ended had not exited after {TERMINATE_MILLISECONDS} milliseconds, so {LOST} keeps their roles and the next provisioning run ends their sessions again', remaining; END IF;"
            ),
        );
    }

    /// Returns the query that selects the pid of every client session,
    /// other than the provisioning's own and a superuser's, of a role in
    /// [`LOST`], of a role in a database that `databases` does not pair it
    /// with, or that holds or waits for a lock of a row of `pg_database`,
    /// `pg_authid` or `pg_auth_members`: a lock of the transaction or
    /// subtransaction that the row's `xmax` names, or a lock of the row
    /// itself. It also selects every session that is still starting, since
    /// it may have passed its CONNECT check before the revocation committed
    /// and PostgreSQL has not set its role yet: PostgreSQL 18 lists such a
    /// session in `pg_stat_activity` with no role, and before 18 it is
    /// missing from `pg_stat_activity` but already holds the lock of its
    /// database's object, which every session takes before its CONNECT
    /// check.
    fn sessions(databases: &str) -> String {
        format!(
            "SELECT s.pid FROM pg_stat_activity s LEFT JOIN pg_roles r ON r.oid = s.usesysid WHERE s.backend_type = 'client backend' AND s.pid <> pg_backend_pid() AND (s.usesysid IS NULL OR NOT r.rolsuper AND (r.rolname IN (SELECT rolname FROM {LOST}) OR (r.rolname, s.datname) NOT IN {databases} OR s.pid IN (SELECT l.pid FROM pg_locks l WHERE (l.locktype = 'transactionid' AND l.transactionid IN (SELECT xmax FROM pg_database UNION ALL SELECT xmax FROM pg_authid UNION ALL SELECT xmax FROM pg_auth_members)) OR (l.locktype = 'tuple' AND l.relation IN ('pg_database'::regclass, 'pg_authid'::regclass, 'pg_auth_members'::regclass))))) UNION SELECT l.pid FROM pg_locks l WHERE l.locktype = 'object' AND l.classid = 'pg_database'::regclass AND l.pid <> pg_backend_pid() AND l.pid NOT IN (SELECT a.pid FROM pg_stat_activity a WHERE a.pid IS NOT NULL)"
        )
    }

    /// Appends the SQL that ends every session that `sessions` selects at
    /// once, and then waits for them together, for at most
    /// [`TERMINATE_MILLISECONDS`] in all, so a session that is slow to exit
    /// cannot keep the others running or use up the statement's time. A
    /// session counts as running while `pg_stat_activity` or `pg_locks`
    /// lists its pid. `then` runs last, with `remaining` holding how many
    /// are still running. A session that exits between the listing and its
    /// end makes PostgreSQL warn that its process is not a backend, which
    /// reads like a fault, so warnings are off meanwhile.
    pub(super) fn terminate(sql: &mut String, sessions: &str, then: &str) {
        let _ = writeln!(
            sql,
            "DO $mxv$ DECLARE pids integer[]; remaining bigint; started timestamptz := clock_timestamp(); BEGIN PERFORM set_config('client_min_messages', 'error', true); pids := ARRAY({sessions}); PERFORM pg_terminate_backend(pid) FROM unnest(pids) pid; PERFORM set_config('client_min_messages', 'warning', true); LOOP PERFORM pg_stat_clear_snapshot(); remaining := (SELECT count(*) FROM unnest(pids) pid WHERE pid IN (SELECT a.pid FROM pg_stat_activity a UNION SELECT l.pid FROM pg_locks l)); EXIT WHEN remaining = 0 OR clock_timestamp() >= started + interval '{TERMINATE_MILLISECONDS} milliseconds'; PERFORM pg_sleep(0.01); END LOOP;{then} END $mxv$;"
        );
    }

    /// Appends the SQL that builds the list of statements that `statements`
    /// selects, which make the first change of each row the transaction
    /// changes, lists the sessions that `sessions` selects, ends them and
    /// runs the statements. Both lists are built before the first session
    /// is ended, so no scan of the catalogs lies between the termination
    /// and the first change. When a statement waits
    /// longer than [`LOCK_WAIT`] for a lock, a session that opened after
    /// the termination holds it: the statements are undone, and the
    /// sessions are ended and the statements run again, at most
    /// [`LOCK_TRIES`] times, after which the run fails. A try also ends
    /// when a session that held a row commits its change while a statement
    /// waits for it, which PostgreSQL reports as the row having been
    /// changed or deleted concurrently. Each try reads
    /// `pg_stat_activity` afresh, since PostgreSQL otherwise keeps the
    /// first try's copy for the whole transaction and a later try would
    /// not see a session that logged in after it. Once they ran, a
    /// session that wants one of these rows waits for the transaction, and
    /// the transaction's later changes of the row do not wait for it, since
    /// they change the row's new version, which only the transaction sees.
    /// Warnings are off while the sessions end, as in [`Self::terminate`].
    fn locked(sql: &mut String, sessions: &str, statements: &str) {
        let _ = writeln!(
            sql,
            "DO $mxv$ DECLARE statements text[]; statement text; tries integer := 0; BEGIN PERFORM set_config('lock_timeout', '{LOCK_WAIT}', true); LOOP tries := tries + 1; statements := ARRAY({statements}); PERFORM pg_stat_clear_snapshot(); PERFORM set_config('client_min_messages', 'error', true); PERFORM pg_terminate_backend(pid) FROM unnest(ARRAY({sessions})) pid; PERFORM set_config('client_min_messages', 'warning', true); BEGIN FOREACH statement IN ARRAY statements LOOP EXECUTE statement; END LOOP; EXIT; EXCEPTION WHEN lock_not_available OR internal_error THEN IF tries >= {LOCK_TRIES} OR {NOT_CONCURRENT} THEN RAISE; END IF; END; END LOOP; PERFORM set_config('lock_timeout', '5s', true); END $mxv$;"
        );
    }

    /// Appends the SQL that revokes every CONNECT and TEMPORARY that a
    /// role other than a database's owner or a superuser granted, the
    /// CONNECT and TEMPORARY that `direct` selects, every grant option on
    /// them, and both from PUBLIC on every database, the maintenance
    /// database `postgres` and the template `template1` included.
    /// Provisioning never makes a grant of the first kind or a grant
    /// option, so this leaves each role only what the owner granted it.
    ///
    /// PostgreSQL revokes a grant as the grantor it picks for the current
    /// role, which is the role itself only while it holds the grant option
    /// directly, and does not cascade past a role that is a member of the
    /// owner. So each grant that a role passed on is revoked on its own:
    /// the owner first grants the grantor that privilege with the grant
    /// option, the grantor revokes it with CASCADE, and the owner takes the
    /// privilege back from the grantor when it did not hold it before. No
    /// statement walks the grant graph, so a cycle in it ends nothing early
    /// and costs one statement per grant. The rest is revoked as the owner,
    /// which the superuser acts as, with CASCADE.
    fn revoke_grants(sql: &mut String, direct: &str) {
        sql.push_str(
            "SELECT format('GRANT %1$s ON DATABASE %2$I TO %3$I WITH GRANT OPTION; SET ROLE %3$I; REVOKE %1$s ON DATABASE %2$I FROM %4$s CASCADE; RESET ROLE%5$s', a.privilege_type, d.datname, g.rolname, CASE a.grantee WHEN 0 THEN 'PUBLIC' ELSE quote_ident(r.rolname) END, CASE WHEN EXISTS (SELECT FROM aclexplode(d.datacl) o WHERE o.grantee = a.grantor AND o.grantor = d.datdba AND o.privilege_type = a.privilege_type) THEN '' ELSE format('; REVOKE %s ON DATABASE %I FROM %I CASCADE', a.privilege_type, d.datname, g.rolname) END) FROM pg_database d CROSS JOIN LATERAL aclexplode(d.datacl) a JOIN pg_roles g ON g.oid = a.grantor LEFT JOIN pg_roles r ON r.oid = a.grantee WHERE a.privilege_type IN ('CONNECT', 'TEMPORARY') AND a.grantor <> d.datdba AND NOT g.rolsuper \\gexec\n",
        );
        let _ = writeln!(
            sql,
            "SELECT format('REVOKE CONNECT, TEMPORARY ON DATABASE %I FROM %I CASCADE', d.datname, r.rolname) {direct} GROUP BY d.datname, r.rolname \\gexec"
        );
        let _ = writeln!(
            sql,
            "SELECT format('REVOKE GRANT OPTION FOR CONNECT, TEMPORARY ON DATABASE %I FROM %I CASCADE', d.datname, r.rolname) {} GROUP BY d.datname, r.rolname \\gexec",
            direct_grants("AND a.is_grantable")
        );
        let _ = writeln!(sql, "{PUBLIC} \\gexec");
    }
}

/// Returns the `FROM` and `WHERE` clauses that select each CONNECT and
/// TEMPORARY that a database's owner granted to a role other than itself
/// or a superuser, narrowed by `and`. A grant that another role made is
/// left out, since a `REVOKE` as the owner cannot take it away, and
/// [`PostgresSpec::revoke_grants`] revokes it as that role. A grant that a
/// superuser made in the owner's place with `GRANTED BY` is left out too,
/// since no process role can make one.
fn direct_grants(and: &str) -> String {
    format!(
        "FROM pg_database d CROSS JOIN LATERAL aclexplode(d.datacl) a JOIN pg_roles r ON r.oid = a.grantee WHERE a.privilege_type IN ('CONNECT', 'TEMPORARY') AND a.grantor = d.datdba AND NOT r.rolsuper AND r.oid <> d.datdba {and}"
    )
}
