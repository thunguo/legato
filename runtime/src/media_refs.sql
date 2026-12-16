-- Common case first. The caller stops reading as soon as every candidate is safe.
SELECT img.value FROM run_options o, json_each(o.settings,'$.images') img WHERE img.type='text'
UNION ALL
SELECT img.value FROM rounds r, json_each(r.meta,'$.images') img WHERE img.type='text'
UNION ALL
-- 0.12.0 stored the opening images on the participant configuration.
SELECT img.value FROM rounds r, json_each(r.meta,'$.team') p, json_each(p.value,'$.images') img WHERE img.type='text'
UNION ALL
SELECT img.value FROM members m, json_each(m.prefs,'$.images') img WHERE img.type='text'
UNION ALL
-- Keep snapshots and receipts even if the originating turn is no longer present.
SELECT img.value FROM rounds r, json_each(r.seed) msg, json_each(msg.value,'$.images') img WHERE img.type='text'
UNION ALL
SELECT img.value FROM workflows w, json_each(w.doc,'$.runs') run, json_each(run.value,'$.seed') msg,
    json_each(msg.value,'$.images') img WHERE img.type='text'
UNION ALL
SELECT img.value FROM input_receipts r, json_each(r.sent) msg, json_each(msg.value,'$.images') img WHERE img.type='text'
