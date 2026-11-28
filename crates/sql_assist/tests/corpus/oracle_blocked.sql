insert into orders values (1)
INSERT ALL INTO orders VALUES (1) SELECT * FROM dual
update orders set a = 1
delete from orders
delete orders where id = 1
merge into orders using dual on (1=0) when not matched then insert values (1)
drop table orders
truncate table orders
create table orders_copy as select * from orders
alter table orders add z int
create index i on orders (id)
create or replace view v as select * from orders
grant select on orders to bob
revoke select on orders from bob
select * from orders for update
select * from orders for update skip locked
lock table orders in exclusive mode
comment on table orders is 'x'
rename orders to other
flashback table orders to before drop
purge table orders
analyze table orders compute statistics
explain plan for select * from orders
select * from orders@remote
with x as (select 1 from dual) delete from orders
  /* select */ drop table orders
insert into hr.employees values (1)
INSERT ALL INTO hr.employees VALUES (1) SELECT * FROM dual
update hr.employees set a = 1
delete from hr.employees
delete hr.employees where id = 1
merge into hr.employees using dual on (1=0) when not matched then insert values (1)
drop table hr.employees
truncate table hr.employees
create table hr.employees_copy as select * from hr.employees
alter table hr.employees add z int
create index i on hr.employees (id)
create or replace view v as select * from hr.employees
grant select on hr.employees to bob
revoke select on hr.employees from bob
select * from hr.employees for update
select * from hr.employees for update skip locked
lock table hr.employees in exclusive mode
comment on table hr.employees is 'x'
rename hr.employees to other
flashback table hr.employees to before drop
purge table hr.employees
analyze table hr.employees compute statistics
explain plan for select * from hr.employees
select * from hr.employees@remote
with x as (select 1 from dual) delete from hr.employees
  /* select */ drop table hr.employees
insert into "Order" values (1)
INSERT ALL INTO "Order" VALUES (1) SELECT * FROM dual
update "Order" set a = 1
delete from "Order"
delete "Order" where id = 1
merge into "Order" using dual on (1=0) when not matched then insert values (1)
drop table "Order"
truncate table "Order"
create table "Order"_copy as select * from "Order"
alter table "Order" add z int
create index i on "Order" (id)
create or replace view v as select * from "Order"
grant select on "Order" to bob
revoke select on "Order" from bob
select * from "Order" for update
select * from "Order" for update skip locked
lock table "Order" in exclusive mode
comment on table "Order" is 'x'
rename "Order" to other
flashback table "Order" to before drop
purge table "Order"
analyze table "Order" compute statistics
explain plan for select * from "Order"
select * from "Order"@remote
with x as (select 1 from dual) delete from "Order"
  /* select */ drop table "Order"
insert into t values (1)
INSERT ALL INTO t VALUES (1) SELECT * FROM dual
update t set a = 1
delete from t
delete t where id = 1
merge into t using dual on (1=0) when not matched then insert values (1)
drop table t
truncate table t
create table t_copy as select * from t
alter table t add z int
create index i on t (id)
create or replace view v as select * from t
grant select on t to bob
revoke select on t from bob
select * from t for update
select * from t for update skip locked
lock table t in exclusive mode
comment on table t is 'x'
rename t to other
flashback table t to before drop
purge table t
analyze table t compute statistics
explain plan for select * from t
select * from t@remote
with x as (select 1 from dual) delete from t
  /* select */ drop table t
insert into sales_2026 values (1)
INSERT ALL INTO sales_2026 VALUES (1) SELECT * FROM dual
update sales_2026 set a = 1
delete from sales_2026
delete sales_2026 where id = 1
merge into sales_2026 using dual on (1=0) when not matched then insert values (1)
drop table sales_2026
truncate table sales_2026
create table sales_2026_copy as select * from sales_2026
alter table sales_2026 add z int
create index i on sales_2026 (id)
create or replace view v as select * from sales_2026
grant select on sales_2026 to bob
revoke select on sales_2026 from bob
select * from sales_2026 for update
select * from sales_2026 for update skip locked
lock table sales_2026 in exclusive mode
comment on table sales_2026 is 'x'
rename sales_2026 to other
flashback table sales_2026 to before drop
purge table sales_2026
analyze table sales_2026 compute statistics
explain plan for select * from sales_2026
select * from sales_2026@remote
with x as (select 1 from dual) delete from sales_2026
  /* select */ drop table sales_2026
insert into app$log values (1)
INSERT ALL INTO app$log VALUES (1) SELECT * FROM dual
update app$log set a = 1
delete from app$log
delete app$log where id = 1
merge into app$log using dual on (1=0) when not matched then insert values (1)
drop table app$log
truncate table app$log
create table app$log_copy as select * from app$log
alter table app$log add z int
create index i on app$log (id)
create or replace view v as select * from app$log
grant select on app$log to bob
revoke select on app$log from bob
select * from app$log for update
select * from app$log for update skip locked
lock table app$log in exclusive mode
comment on table app$log is 'x'
rename app$log to other
flashback table app$log to before drop
purge table app$log
analyze table app$log compute statistics
explain plan for select * from app$log
select * from app$log@remote
with x as (select 1 from dual) delete from app$log
  /* select */ drop table app$log
begin delete from t; end;
begin null; end;
declare n number; begin n := 1; end;
begin commit; insert into t values (1); end;
BEGIN EXECUTE IMMEDIATE 'drop table t'; END;
call do_things()
exec do_things
execute immediate 'drop table t'
with function f return number is begin return 1; end; select f from dual
with procedure p is begin null; end; select 1 from dual
select * from (with function f return number is pragma autonomous_transaction; begin return 1; end; select f from dual)
select seq.nextval from dual
select "SEQ"."NEXTVAL" from dual
select remote_function@link() from dual
select utl_http.request('http://x') from dual
select UTL_HTTP.REQUEST('http://x') from dual
select utl_inaddr.get_host_address('x') from dual
select "UTL_FILE"."FGETATTR"(1) from dual
select dbms_lock.sleep(1) from dual
select dbms_pipe.receive_message('x') from dual
select dbms_xmlgen.getxml('delete from t') from dual
select dbms_scheduler.generate_job_name from dual
select sys.dbms_lock.sleep(1) from dual
select sys.utl_http.request('x') from dual
select ctx_doc.filter(1) from dual
select apex_web_service.make_rest_request('x','GET') from dual
select dbms_lob.createtemporary from dual
set transaction read write
set role dba
set role all
set constraints all deferred
savepoint a
rollback to savepoint a
rollback to a
commit force '1.2.3'
rollback force '1.2.3'
alter session set read_only = false
ALTER SESSION SET READ_ONLY=FALSE
alter session set current_schema = hr read_only = false
alter session set events '10046 trace name context forever'
alter session set "_x" = true
alter session enable parallel dml
alter session close database link remote
alter session set current_schema = (select 1 from dual)
alter session advise commit
alter session set
alter system kill session '1,2'
alter system set read_only = false
alter database open
alter user bob identified by x
create user bob identified by x
drop user bob cascade
create or replace function f return number is begin return 1; end;
create or replace package p is end;
create trigger g before insert on t begin null; end;
create sequence s
drop sequence s
create public synonym a for b
create database link r connect to u identified by p using 'x'
shutdown immediate
startup
audit all
noaudit all
associate statistics with columns t.a using x
disassociate statistics from columns t.a
administer key management set keystore open identified by x
show user
describe t

   
vacuum
select httpuritype('http://example.com/x').getclob() from dual
select HTTPURITYPE.createuri('http://example.com').getblob() from dual
select sys.httpuritype('http://example.com').getclob() from dual
select "SYS"."HTTPURITYPE"('http://example.com').getclob() from dual
select sys.urifactory.geturi('/oradb/SCOTT/EMP').getclob() from dual
select dburitype('/ORADB/SCOTT/EMP').getxml() from dual
select dbms_lob.getlength(bfilename('DIR', 'secret.txt')) from dual
