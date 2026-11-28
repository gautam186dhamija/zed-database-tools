-- zed-db: source=playground_oracle
-- Oracle playground: start the server with scripts/test-oracle.sh.

SELECT q'[it's;]' AS quoted FROM dual;

SELECT sysdate AS today, 1.50 AS price, hextoraw('00ff') AS raw_value FROM dual;

SELECT table_name FROM user_tables ORDER BY table_name;

-- A block ends with a line holding only "/". It needs read-write mode.
BEGIN
  DBMS_OUTPUT.PUT_LINE('hello from PL/SQL');
END;
/

-- Blocked while read-only.
CREATE TABLE playground_note (id NUMBER);
