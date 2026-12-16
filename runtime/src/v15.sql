-- Earlier candidate merges saved a checkpoint after publishing the selected
-- answer, in the same transaction. Recover only an unambiguous public anchor
-- with that exact message sequence, project and set of published paths.
WITH matches AS (
  SELECT p.id, g.anchor
  FROM points p
  JOIN messages m ON m.seq = p.seq
  JOIN rounds g ON g.anchor = m.turn AND g.parent = p.session
  JOIN sessions s ON s.id = g.parent
  WHERE p.kind = 'before' AND p.title = '合入前' AND p.turn IS NULL
    AND g.state = 'done' AND g.picked IS NOT NULL
    AND NOT EXISTS (SELECT 1 FROM points other WHERE other.turn=g.anchor AND other.kind='before')
    AND NOT EXISTS (SELECT 1 FROM flow_jobs WHERE session=g.parent)
    AND EXISTS (SELECT 1 FROM writes WHERE point=p.id)
    AND NOT EXISTS (
      SELECT 1 FROM writes w WHERE w.point=p.id AND (w.root IS NOT s.cwd OR NOT EXISTS (
        SELECT 1 FROM events e WHERE e.turn=g.anchor AND e.kind='diff' AND json_extract(e.data,'$.path')=w.path)))
    AND NOT EXISTS (
      SELECT 1 FROM events e WHERE e.turn=g.anchor AND e.kind='diff' AND NOT EXISTS (
        SELECT 1 FROM writes w WHERE w.point=p.id AND w.path=json_extract(e.data,'$.path')))
), unique_merges AS (
  SELECT min(id) AS id, anchor FROM matches GROUP BY anchor HAVING count(*)=1
)
UPDATE points SET turn=u.anchor FROM unique_merges u WHERE points.id=u.id;
PRAGMA user_version=15;
