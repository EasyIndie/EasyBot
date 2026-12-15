# Privacy and Data Subject Request Runbook

This document is a technical baseline for EasyBot operators, not publishable legal text. Before launch, legal counsel should review the privacy policy, terms of service, data processing agreements and cross-border arrangements against the operating entity, regions, customer types and connected platforms.

## Data processed by EasyBot

EasyBot may store chat platform identifiers, chat and user identifiers, display names, message bodies, raw platform events, bot replies, outbound delivery requests and results, manual reconciliation evidence, timestamps, session metadata, API key hashes, usage metrics and admin audit records. Operators must maintain a data inventory based on the platforms and configuration actually enabled, not rely on this list alone.

## Data export

An operator holding `sessionsread` may export one session page by page:

```http
GET /api/v1/sessions/{session_key}/export?limit=500&offset=0
Authorization: Bearer <authorized-key>
```

The response contains session data, message bodies, raw data, and outbound delivery requests/results/manual reconciliation evidence for that platform chat. Messages and deliveries are paged separately: continue with `next_offset` while `truncated=true`, and with `next_delivery_offset` while `deliveries_truncated=true`; only when both are false is the session fully exported. Each record category returns up to 1,000 rows per page. `before` can bound message time, but use offset for complete exports to avoid missing messages with identical timestamps across pages. Pause new writes for the session during export or fix the time boundary at start. Export actions are written to the audit ledger. Export files are sensitive: encrypt in transit, expire quickly and delete after delivery.

## Cascade deletion

An operator holding `sessionsmanage` may delete a session:

```http
DELETE /api/v1/sessions/{session_key}
Authorization: Bearer <authorized-key>
```

This removes all message bodies, `raw_data` and outbound delivery records (request bodies, platform results, reconciliation evidence and internal caller IDs) for the session, then deletes the session record, returning `deleted_messages` and `deleted_deliveries`. Orphaned data is still deleted when it can be located from the `platform:chat_id` session key even if the session index is gone. Deletion is written to the audit ledger. Message TTL cleanup uses the same retention window to delete expired deliveries.

Deletion only affects the online database controlled by EasyBot. It does not recall messages on chat platforms and does not immediately erase encrypted backups, external logs, Prometheus data or copies kept by customers. Operators must define backup expiry, log redaction and downstream-processor notification procedures, and disclose actual deletion timelines in their external policy.

## Request handling flow

1. Verify the requester's identity and control over the target chat account to avoid disclosing data to impostors.
2. Record request id, legal basis, scope, received time and statutory deadline; do not write ID documents into audit metadata.
3. Confirm legally required retention, litigation holds or security investigations; any refusal or extension must be approved by the compliance owner.
4. Use least-privilege, short-lived API keys for export/delete and keep the audit event IDs.
5. Verify all pages were exported, or that online message queries are empty; notify Webhook/log/backup and other processor owners when needed.
6. Confirm completion to the requester over an authenticated channel and close the ticket per internal policy.

## Launch gates

- Clarify whether the operator is controller, processor or both, and sign matching agreements with commercial customers;
- Confirm bot authorization scope, data-use restrictions and deletion capability for each platform;
- Configure message and session retention; do not retain indefinitely by default;
- Define data residency, cross-border transfers, sub-processors and government-request handling;
- Name a security incident contact, data-breach assessment and notification deadlines;
- Periodically sample export completeness, cascade deletion, backup expiry deletion and audit-chain alerts.
