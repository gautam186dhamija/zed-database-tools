insert into orders values (1)
INSERT INTO orders (a) SELECT 1
update orders set a = 1
UPDATE orders SET a = 1 WHERE id = 2
delete from orders
delete from orders where id = 1
drop table orders
truncate table orders
create table orders_copy (a int)
create table x as select * from orders
alter table orders add column z int
create index i on orders (id)
create view v as select * from orders
grant select on orders to bob
revoke select on orders from bob
select * into outfile_6 from orders
select * from orders for update
select * from orders for share
with d as (select 1) delete from orders
with d as (select 1) update orders set a = 1
explain analyze delete from orders
explain analyze update orders set a = 1
lock table orders
  -- harmless /* x */  delete from orders
/* select */ drop table orders
analyze orders
insert into customers values (1)
INSERT INTO customers (a) SELECT 1
update customers set a = 1
UPDATE customers SET a = 1 WHERE id = 2
delete from customers
delete from customers where id = 1
drop table customers
truncate table customers
create table customers_copy (a int)
create table x as select * from customers
alter table customers add column z int
create index i on customers (id)
create view v as select * from customers
grant select on customers to bob
revoke select on customers from bob
select * into outfile_9 from customers
select * from customers for update
select * from customers for share
with d as (select 1) delete from customers
with d as (select 1) update customers set a = 1
explain analyze delete from customers
explain analyze update customers set a = 1
lock table customers
  -- harmless /* x */  delete from customers
/* select */ drop table customers
analyze customers
insert into app.items values (1)
INSERT INTO app.items (a) SELECT 1
update app.items set a = 1
UPDATE app.items SET a = 1 WHERE id = 2
delete from app.items
delete from app.items where id = 1
drop table app.items
truncate table app.items
create table app.items_copy (a int)
create table x as select * from app.items
alter table app.items add column z int
create index i on app.items (id)
create view v as select * from app.items
grant select on app.items to bob
revoke select on app.items from bob
select * into outfile_9 from app.items
select * from app.items for update
select * from app.items for share
with d as (select 1) delete from app.items
with d as (select 1) update app.items set a = 1
explain analyze delete from app.items
explain analyze update app.items set a = 1
lock table app.items
  -- harmless /* x */  delete from app.items
/* select */ drop table app.items
analyze app.items
insert into "Order" values (1)
INSERT INTO "Order" (a) SELECT 1
update "Order" set a = 1
UPDATE "Order" SET a = 1 WHERE id = 2
delete from "Order"
delete from "Order" where id = 1
drop table "Order"
truncate table "Order"
create table "Order"_copy (a int)
create table x as select * from "Order"
alter table "Order" add column z int
create index i on "Order" (id)
create view v as select * from "Order"
grant select on "Order" to bob
revoke select on "Order" from bob
select * into outfile_7 from "Order"
select * from "Order" for update
select * from "Order" for share
with d as (select 1) delete from "Order"
with d as (select 1) update "Order" set a = 1
explain analyze delete from "Order"
explain analyze update "Order" set a = 1
lock table "Order"
  -- harmless /* x */  delete from "Order"
/* select */ drop table "Order"
analyze "Order"
insert into t values (1)
INSERT INTO t (a) SELECT 1
update t set a = 1
UPDATE t SET a = 1 WHERE id = 2
delete from t
delete from t where id = 1
drop table t
truncate table t
create table t_copy (a int)
create table x as select * from t
alter table t add column z int
create index i on t (id)
create view v as select * from t
grant select on t to bob
revoke select on t from bob
select * into outfile_1 from t
select * from t for update
select * from t for share
with d as (select 1) delete from t
with d as (select 1) update t set a = 1
explain analyze delete from t
explain analyze update t set a = 1
lock table t
  -- harmless /* x */  delete from t
/* select */ drop table t
analyze t
begin read write
start transaction read write
commit and chain
rollback and chain
call do_things()
drop database app
create user bob
create function f() returns int return 1
set transaction read write
set session transaction read write
shutdown
kill 12
flush privileges
prepare s from 'select 1'
execute s
deallocate prepare s
do 1
rename table a to b

   
; 
drop schema app
vacuum
copy t to '/tmp/x'
copy t from stdin
do $$ begin delete from t; end $$
merge into t using s on true when matched then delete
with gone as (delete from t returning *) select * from gone
with made as (insert into t values (1) returning *) select * from made
select * into backup from t
select * from t for no key update
select * from t for key share
explain (analyze) delete from t
explain analyze create table x as select 1
set role admin
set session authorization admin
reset all
reset role
set default_transaction_read_only = off
set transaction_read_only to off
set session characteristics as transaction read write
commit prepared 'x'
prepare transaction 'x'
listen c
notify c
unlisten *
discard all
load 'lib'
reindex table t
cluster t
refresh materialized view m
comment on table t is 'x'
security label on table t is 'x'
declare c cursor for select 1
fetch from c
checkpoint
reassign owned by a to b
import foreign schema s from server x into p
select set_config('transaction_read_only', 'off', true)
select pg_terminate_backend(1)
select "set_config"('a','b',false)
select pg_catalog.set_config('a','b',false)
select pg_advisory_lock(1)
select dblink_exec('x', 'delete from t')
select lo_export(1, '/tmp/x')
select query_to_xml('delete from t', true, true, '')
select U&"set\005Fconfig"('a','b',false)
select pg_notify('a','b')
select pg_reload_conf()
