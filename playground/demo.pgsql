-- zed-db: source=playground
-- PostgreSQL playground. Click a ▶ in the gutter, from top to bottom.
SELECT 1;

CREATE TABLE IF NOT EXISTS orders (
    id serial PRIMARY KEY,
    status text NOT NULL,
    total numeric(10, 2) NOT NULL
);

INSERT INTO orders (status, total) VALUES ('new', 250.00), ('new', 40.50);

SELECT 'a;b' AS text,
       id, status, total
FROM orders
WHERE total > 100;

BEGIN;
UPDATE orders SET status = 'paid' WHERE id = 1;
ROLLBACK;

-- Add " mode=ro" to the first line, then try the INSERT again.
