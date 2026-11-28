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
insert into `Order` values (1)
INSERT INTO `Order` (a) SELECT 1
update `Order` set a = 1
UPDATE `Order` SET a = 1 WHERE id = 2
delete from `Order`
delete from `Order` where id = 1
drop table `Order`
truncate table `Order`
create table `Order`_copy (a int)
create table x as select * from `Order`
alter table `Order` add column z int
create index i on `Order` (id)
create view v as select * from `Order`
grant select on `Order` to bob
revoke select on `Order` from bob
select * into outfile_7 from `Order`
select * from `Order` for update
select * from `Order` for share
with d as (select 1) delete from `Order`
with d as (select 1) update `Order` set a = 1
explain analyze delete from `Order`
explain analyze update `Order` set a = 1
lock table `Order`
  -- harmless /* x */  delete from `Order`
/* select */ drop table `Order`
analyze `Order`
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
replace into t values (1)
replace t set a = 1
load data infile '/etc/passwd' into table t
load xml infile 'x' into table t
select * from t into outfile '/tmp/x'
select 1 into dumpfile '/tmp/x'
select 1 into @x
select * from t lock in share mode
select load_file('/etc/passwd')
select `load_file`('/etc/passwd')
select LOAD_FILE ('/x')
select sys_exec('id')
select get_lock('a', 10)
select release_all_locks()
select benchmark(100000000, md5('x'))
select /*! load_file('/x') */ 1
/*!50000 drop table t */
/*M!100100 drop table t */
select 1 /*M! into outfile '/tmp/x' */
select 1 /*!50000 , load_file('/x') */
/*! delete */ from t
set global time_zone = '+00:00'
set @@global.max_execution_time = 1
set persist max_connections = 1
set sql_mode = 'ANSI_QUOTES'
set session transaction_read_only = 0
set @@session.tx_read_only = off
set transaction_read_only = 0
set autocommit = 1
set foreign_key_checks = 0
set sql_log_bin = 0
set names latin1
set character set latin1
set password = 'x'
set role admin
set default role all to bob
set @a = 1, global read_only = 0
set @a = 1, session transaction_read_only = 0
set time_zone = 'x', sql_mode = ''
set @a = (select get_lock('a',1))
set @@transaction_read_only = 0
commit release
rollback release
begin not atomic delete from t; end
optimize table t
repair table t
check table t
analyze table t
install plugin x soname 'y'
uninstall plugin x
change master to master_host='x'
start slave
start replica
stop replica
reset master
purge binary logs before now()
handler t open
xa start 'x'
unlock tables
import table from 'x'
cache index t in c
explain analyze insert into t values (1)
grant all on *.* to bob with grant option
create trigger g before insert on t for each row set new.a = 1
create event e on schedule every 1 day do delete from t
alter user bob identified by 'x'
drop trigger g
insert ignore into t values (1)
