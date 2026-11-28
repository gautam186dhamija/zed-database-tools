-- PostgreSQL playground. Click a ▶ in the gutter.
SELECT 1;

SELECT 'a;b' AS text,
       id
FROM orders
WHERE total > 100;

BEGIN;
UPDATE orders SET status = 'paid' WHERE id = 7;
COMMIT;

CREATE TABLE customers (id int PRIMARY KEY, name text);
