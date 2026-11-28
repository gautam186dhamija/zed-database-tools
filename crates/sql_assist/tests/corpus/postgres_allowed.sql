select * from orders
SELECT id, count(*) FROM orders GROUP BY id HAVING count(*) > 1
select * from orders where note = 'delete from x; drop table y' order by 1 limit 10
select a.id from orders a left join orders b on a.id = b.id
with x as (select * from orders) select count(*) from x
select * from orders union all select * from orders
select exists (select 1 from orders)
select case when id > 0 then 'update' else 'insert' end from orders
/* delete from orders */ select 1 from orders
select 1 from orders -- ; drop table orders
select max(id), min(id), avg(id) from orders
select id from orders where id in (select id from orders)
explain select * from orders
explain delete from orders
explain update orders set a = 1
select row_number() over (partition by id order by id desc) from orders
select * from customers
SELECT id, count(*) FROM customers GROUP BY id HAVING count(*) > 1
select * from customers where note = 'delete from x; drop table y' order by 1 limit 10
select a.id from customers a left join customers b on a.id = b.id
with x as (select * from customers) select count(*) from x
select * from customers union all select * from customers
select exists (select 1 from customers)
select case when id > 0 then 'update' else 'insert' end from customers
/* delete from customers */ select 1 from customers
select 1 from customers -- ; drop table customers
select max(id), min(id), avg(id) from customers
select id from customers where id in (select id from customers)
explain select * from customers
explain delete from customers
explain update customers set a = 1
select row_number() over (partition by id order by id desc) from customers
select * from app.items
SELECT id, count(*) FROM app.items GROUP BY id HAVING count(*) > 1
select * from app.items where note = 'delete from x; drop table y' order by 1 limit 10
select a.id from app.items a left join app.items b on a.id = b.id
with x as (select * from app.items) select count(*) from x
select * from app.items union all select * from app.items
select exists (select 1 from app.items)
select case when id > 0 then 'update' else 'insert' end from app.items
/* delete from app.items */ select 1 from app.items
select 1 from app.items -- ; drop table app.items
select max(id), min(id), avg(id) from app.items
select id from app.items where id in (select id from app.items)
explain select * from app.items
explain delete from app.items
explain update app.items set a = 1
select row_number() over (partition by id order by id desc) from app.items
select * from "Order"
SELECT id, count(*) FROM "Order" GROUP BY id HAVING count(*) > 1
select * from "Order" where note = 'delete from x; drop table y' order by 1 limit 10
select a.id from "Order" a left join "Order" b on a.id = b.id
with x as (select * from "Order") select count(*) from x
select * from "Order" union all select * from "Order"
select exists (select 1 from "Order")
select case when id > 0 then 'update' else 'insert' end from "Order"
/* delete from "Order" */ select 1 from "Order"
select 1 from "Order" -- ; drop table "Order"
select max(id), min(id), avg(id) from "Order"
select id from "Order" where id in (select id from "Order")
explain select * from "Order"
explain delete from "Order"
explain update "Order" set a = 1
select row_number() over (partition by id order by id desc) from "Order"
select * from t
SELECT id, count(*) FROM t GROUP BY id HAVING count(*) > 1
select * from t where note = 'delete from x; drop table y' order by 1 limit 10
select a.id from t a left join t b on a.id = b.id
with x as (select * from t) select count(*) from x
select * from t union all select * from t
select exists (select 1 from t)
select case when id > 0 then 'update' else 'insert' end from t
/* delete from t */ select 1 from t
select 1 from t -- ; drop table t
select max(id), min(id), avg(id) from t
select id from t where id in (select id from t)
explain select * from t
explain delete from t
explain update t set a = 1
select row_number() over (partition by id order by id desc) from t
select 1
select 1 + 1 as two
select now()
select current_user
select upper('into')
begin
start transaction
start transaction read only
commit
rollback
rollback to savepoint a
savepoint a
release savepoint a
commit and no chain
values (1)
show search_path
show all
table orders
set search_path to app, public
set local statement_timeout = '5s'
SET TIME ZONE 'UTC'
reset search_path
set application_name = 'x'
set work_mem = '64MB'
set datestyle = iso
explain (analyze, buffers) select * from t
explain analyze verbose select 1
select "update", $$ insert into x $$ from t
select $tag$ delete $tag$
begin isolation level serializable
end
abort
select pg_size_pretty(1024::bigint)
select pg_get_viewdef('v')
select set_config_value from t
select * from pg_stat_activity
