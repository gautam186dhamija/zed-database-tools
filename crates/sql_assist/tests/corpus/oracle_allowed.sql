select * from orders
SELECT id, count(*) FROM orders GROUP BY id HAVING count(*) > 1
select * from orders where note = 'delete from x; drop table y' order by 1 fetch first 10 rows only
select a.id from orders a left join orders b on a.id = b.id
with x as (select * from orders) select count(*) from x
select * from orders union all select * from orders
select * from orders minus select * from orders
select case when id > 0 then 'update' else 'insert' end from orders
/* delete from orders */ select 1 from orders
select 1 from orders -- ; drop table orders
select row_number() over (partition by id order by id desc) from orders
select * from orders where rownum <= 10
select level from orders connect by level < 5
select id from orders where id in (select id from orders)
select listagg(id, ',') within group (order by id) from orders
select * from hr.employees
SELECT id, count(*) FROM hr.employees GROUP BY id HAVING count(*) > 1
select * from hr.employees where note = 'delete from x; drop table y' order by 1 fetch first 10 rows only
select a.id from hr.employees a left join hr.employees b on a.id = b.id
with x as (select * from hr.employees) select count(*) from x
select * from hr.employees union all select * from hr.employees
select * from hr.employees minus select * from hr.employees
select case when id > 0 then 'update' else 'insert' end from hr.employees
/* delete from hr.employees */ select 1 from hr.employees
select 1 from hr.employees -- ; drop table hr.employees
select row_number() over (partition by id order by id desc) from hr.employees
select * from hr.employees where rownum <= 10
select level from hr.employees connect by level < 5
select id from hr.employees where id in (select id from hr.employees)
select listagg(id, ',') within group (order by id) from hr.employees
select * from "Order"
SELECT id, count(*) FROM "Order" GROUP BY id HAVING count(*) > 1
select * from "Order" where note = 'delete from x; drop table y' order by 1 fetch first 10 rows only
select a.id from "Order" a left join "Order" b on a.id = b.id
with x as (select * from "Order") select count(*) from x
select * from "Order" union all select * from "Order"
select * from "Order" minus select * from "Order"
select case when id > 0 then 'update' else 'insert' end from "Order"
/* delete from "Order" */ select 1 from "Order"
select 1 from "Order" -- ; drop table "Order"
select row_number() over (partition by id order by id desc) from "Order"
select * from "Order" where rownum <= 10
select level from "Order" connect by level < 5
select id from "Order" where id in (select id from "Order")
select listagg(id, ',') within group (order by id) from "Order"
select * from t
SELECT id, count(*) FROM t GROUP BY id HAVING count(*) > 1
select * from t where note = 'delete from x; drop table y' order by 1 fetch first 10 rows only
select a.id from t a left join t b on a.id = b.id
with x as (select * from t) select count(*) from x
select * from t union all select * from t
select * from t minus select * from t
select case when id > 0 then 'update' else 'insert' end from t
/* delete from t */ select 1 from t
select 1 from t -- ; drop table t
select row_number() over (partition by id order by id desc) from t
select * from t where rownum <= 10
select level from t connect by level < 5
select id from t where id in (select id from t)
select listagg(id, ',') within group (order by id) from t
select * from sales_2026
SELECT id, count(*) FROM sales_2026 GROUP BY id HAVING count(*) > 1
select * from sales_2026 where note = 'delete from x; drop table y' order by 1 fetch first 10 rows only
select a.id from sales_2026 a left join sales_2026 b on a.id = b.id
with x as (select * from sales_2026) select count(*) from x
select * from sales_2026 union all select * from sales_2026
select * from sales_2026 minus select * from sales_2026
select case when id > 0 then 'update' else 'insert' end from sales_2026
/* delete from sales_2026 */ select 1 from sales_2026
select 1 from sales_2026 -- ; drop table sales_2026
select row_number() over (partition by id order by id desc) from sales_2026
select * from sales_2026 where rownum <= 10
select level from sales_2026 connect by level < 5
select id from sales_2026 where id in (select id from sales_2026)
select listagg(id, ',') within group (order by id) from sales_2026
select * from app$log
SELECT id, count(*) FROM app$log GROUP BY id HAVING count(*) > 1
select * from app$log where note = 'delete from x; drop table y' order by 1 fetch first 10 rows only
select a.id from app$log a left join app$log b on a.id = b.id
with x as (select * from app$log) select count(*) from x
select * from app$log union all select * from app$log
select * from app$log minus select * from app$log
select case when id > 0 then 'update' else 'insert' end from app$log
/* delete from app$log */ select 1 from app$log
select 1 from app$log -- ; drop table app$log
select row_number() over (partition by id order by id desc) from app$log
select * from app$log where rownum <= 10
select level from app$log connect by level < 5
select id from app$log where id in (select id from app$log)
select listagg(id, ',') within group (order by id) from app$log
select 1 from dual
select sysdate from dual
select systimestamp, user from dual
select q'[delete from t; ']' from dual
select N'drop table' from dual
select 'it''s' from dual
select seq.currval from dual
select sys_context('userenv','session_user') from dual
select dbms_lob.getlength(body) from docs
select DBMS_LOB.SUBSTR(body, 10, 1) from docs
select dbms_random.value from dual
select dbms_utility.get_time from dual
select "update", "delete" from t
select * from user_tables
select * from all_objects where owner = user
commit
rollback
commit work
rollback work
set transaction read only
set transaction isolation level serializable
set transaction isolation level read committed name 'x'
alter session set current_schema = hr
alter session set nls_date_format = 'YYYY-MM-DD'
alter session set time_zone = '+00:00'
alter session set nls_language = american nls_territory = america
ALTER SESSION SET CURRENT_SCHEMA = "Sales"
with a as (select 1 as n from dual), b as (select n from a) select * from b
select * from dual where 1 = 1
