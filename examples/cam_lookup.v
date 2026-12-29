// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/cam_lookup.ddl -o examples/cam_lookup.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module CamServer__u16__u32__8 (
    input         clk,
    input         rst_n,
    input  [1:0]  req_wsalt,
    output [1:0]  req_rsalt,
    input  [99:0] req_data,
    output [1:0]  rsp_wsalt,
    input  [1:0]  rsp_rsalt,
    output [67:0] rsp_data
);

  reg [7:0] table__valid;
  reg [127:0] table__keys;
  reg [255:0] table__vals;
  reg [3:0] state;
  reg [1:0] req_rsalt_q;
  reg [33:0] rsp_e0;
  reg [33:0] rsp_e1;
  reg [1:0] rsp_wsalt_q;
  reg [15:0] _local0_k_r;
  reg [47:0] e_r;
  reg [15:0] k_r;
  reg [31:0] v_r;
  reg __s1_done;
  reg [32:0] __s1_ret;
  reg [7:0] __s1_hits;
  reg __s2_done;
  reg __s2_ret;
  reg [7:0] __s2_hits;
  reg __s3_done;
  reg __s3_ret;
  reg [7:0] __s3_hits;

  wire req_empty = req_wsalt == req_rsalt_q;
  wire req_ridx = req_rsalt_q[0] ^ req_rsalt_q[1];
  wire [49:0] req_item = req_ridx ? req_data[99:50] : req_data[49:0];
  wire rsp_full = rsp_wsalt_q == (~rsp_rsalt);
  wire n24 = !rsp_full;
  wire rsp_widx = rsp_wsalt_q[0] ^ rsp_wsalt_q[1];
  wire in_s0 = state == 4'd0;
  wire in_s1 = state == 4'd1;
  wire in_s2 = state == 4'd2;
  wire in_s3 = state == 4'd3;
  wire in_s4 = state == 4'd4;
  wire in_s5 = state == 4'd5;
  wire in_s6 = state == 4'd6;
  wire in_s7 = state == 4'd7;
  wire in_s8 = state == 4'd8;
  wire in_s9 = state == 4'd9;
  wire in_s10 = state == 4'hA;
  wire fire_s0 = in_s0 & (!req_empty);
  wire fire_s2 = in_s2 & n24;
  wire fire_s3 = in_s3 & n24;
  wire fire_s5 = in_s5 & n24;
  wire fire_s6 = in_s6 & n24;
  wire fire_s8 = in_s8 & n24;
  wire fire_s9 = in_s9 & n24;
  wire fire_s10 = in_s10 & n24;
  wire [1:0] sel_s0 = req_item[49:48];
  wire [15:0] k = req_item[47:32];
  wire [15:0] _local0_k = req_item[47:32];
  wire [7:0] __s1_hits_1 = 8'd0;
  wire [7:0] n74 = table__valid >> 1'b0;
  wire [7:0] n80 = {__s1_hits_1[7:1], ((n74[0]) & (table__keys[15:0] == k_r))};
  wire [7:0] n82 = table__valid >> 1'b1;
  wire [7:0] n89 = {n80[7:2], ((n82[0]) & (table__keys[31:16] == k_r)), n80[0]};
  wire [7:0] n91 = table__valid >> 2'd2;
  wire [7:0] n98 = {n89[7:3], ((n91[0]) & (table__keys[47:32] == k_r)), n89[1:0]};
  wire [7:0] n100 = table__valid >> 2'd3;
  wire [7:0] n107 = {n98[7:4], ((n100[0]) & (table__keys[63:48] == k_r)), n98[2:0]};
  wire [7:0] n109 = table__valid >> 3'd4;
  wire [7:0] n116 = {n107[7:5], ((n109[0]) & (table__keys[79:64] == k_r)), n107[3:0]};
  wire [7:0] n118 = table__valid >> 3'd5;
  wire [7:0] n125 = {n116[7:6], ((n118[0]) & (table__keys[95:80] == k_r)), n116[4:0]};
  wire [7:0] n127 = table__valid >> 3'd6;
  wire [7:0] n134 = {n125[7], ((n127[0]) & (table__keys[111:96] == k_r)), n125[5:0]};
  wire [7:0] n136 = table__valid >> 3'd7;
  wire [7:0] n142 = {((n136[0]) & (table__keys[127:112] == k_r)), n134[6:0]};
  wire __s1_found = ((n142[0] | n142[1]) | (n142[2] | n142[3])) | ((n142[4] | n142[5]) | (n142[6] | n142[7]));
  wire n216 = !__s1_found;
  wire [32:0] __st_expr_0 = n216 ? 33'd0 : (__s1_found ? {1'b1, ((((n142[0] ? table__vals[31:0] : 32'd0) | (n142[1] ? table__vals[63:32] : 32'd0)) | ((n142[2] ? table__vals[95:64] : 32'd0) | (n142[3] ? table__vals[127:96] : 32'd0))) | (((n142[4] ? table__vals[159:128] : 32'd0) | (n142[5] ? table__vals[191:160] : 32'd0)) | ((n142[6] ? table__vals[223:192] : 32'd0) | (n142[7] ? table__vals[255:224] : 32'd0))))} : 33'd0);
  wire sel_s1 = __st_expr_0[32];
  wire [31:0] v = __st_expr_0[31:0];
  wire [15:0] __s2_key = e_r[47:32];
  wire [31:0] __s2_val = e_r[31:0];
  wire [7:0] __s2_hits_1 = 8'd0;
  wire [7:0] n244 = table__valid >> 1'b0;
  wire [7:0] n250 = {__s2_hits_1[7:1], ((n244[0]) & (table__keys[15:0] == __s2_key))};
  wire [7:0] n252 = table__valid >> 1'b1;
  wire [7:0] n259 = {n250[7:2], ((n252[0]) & (table__keys[31:16] == __s2_key)), n250[0]};
  wire [7:0] n261 = table__valid >> 2'd2;
  wire [7:0] n268 = {n259[7:3], ((n261[0]) & (table__keys[47:32] == __s2_key)), n259[1:0]};
  wire [7:0] n270 = table__valid >> 2'd3;
  wire [7:0] n277 = {n268[7:4], ((n270[0]) & (table__keys[63:48] == __s2_key)), n268[2:0]};
  wire [7:0] n279 = table__valid >> 3'd4;
  wire [7:0] n286 = {n277[7:5], ((n279[0]) & (table__keys[79:64] == __s2_key)), n277[3:0]};
  wire [7:0] n288 = table__valid >> 3'd5;
  wire [7:0] n295 = {n286[7:6], ((n288[0]) & (table__keys[95:80] == __s2_key)), n286[4:0]};
  wire [7:0] n297 = table__valid >> 3'd6;
  wire [7:0] n304 = {n295[7], ((n297[0]) & (table__keys[111:96] == __s2_key)), n295[5:0]};
  wire [7:0] n306 = table__valid >> 3'd7;
  wire [7:0] n312 = {((n306[0]) & (table__keys[127:112] == __s2_key)), n304[6:0]};
  wire n313 = n312[0];
  wire n314 = n312[1];
  wire n315 = n312[2];
  wire n316 = n312[3];
  wire n317 = n312[4];
  wire n318 = n312[5];
  wire n319 = n312[6];
  wire n320 = n312[7];
  wire n321 = n313 | n314;
  wire n324 = n315 | n316;
  wire n327 = n321 | n324;
  wire n332 = n317 | n318;
  wire n335 = n319 | n320;
  wire n338 = n332 | n335;
  wire __s2_found = n327 | n338;
  wire [2:0] __s2_h_idx = {((!n327) & n338), (n327 ? {((!n321) & n324), (n321 ? ((!n313) & n314) : ((!n315) & n316))} : {((!n332) & n335), (n332 ? ((!n317) & n318) : ((!n319) & n320))})};
  wire [255:0] n383 = __s2_found ? {((__s2_h_idx == 3'd7) ? __s2_val : table__vals[255:224]), ((__s2_h_idx == 3'd6) ? __s2_val : table__vals[223:192]), ((__s2_h_idx == 3'd5) ? __s2_val : table__vals[191:160]), ((__s2_h_idx == 3'd4) ? __s2_val : table__vals[159:128]), ((__s2_h_idx == 3'd3) ? __s2_val : table__vals[127:96]), ((__s2_h_idx == 3'd2) ? __s2_val : table__vals[95:64]), ((__s2_h_idx == 3'd1) ? __s2_val : table__vals[63:32]), ((__s2_h_idx == 3'd0) ? __s2_val : table__vals[31:0])} : table__vals;
  wire n384 = !__s2_found;
  wire [7:0] n385 = ~table__valid;
  wire n386 = n385[0];
  wire n387 = n385[1];
  wire n388 = n385[2];
  wire n389 = n385[3];
  wire n390 = n385[4];
  wire n391 = n385[5];
  wire n392 = n385[6];
  wire n393 = n385[7];
  wire n394 = n386 | n387;
  wire n397 = n388 | n389;
  wire n400 = n394 | n397;
  wire n405 = n390 | n391;
  wire n408 = n392 | n393;
  wire n411 = n405 | n408;
  wire __s2_has_free = n400 | n411;
  wire [2:0] __s2_free_idx = {((!n400) & n411), (n400 ? {((!n394) & n397), (n394 ? ((!n386) & n387) : ((!n388) & n389))} : {((!n405) & n408), (n405 ? ((!n390) & n391) : ((!n392) & n393))})};
  wire n421 = !__s2_has_free;
  wire n424 = n421 ? 1'b1 : __s2_found;
  wire n426 = !n424;
  wire branch_s4 = n384 ? (n426 ? 1'b1 : (n421 ? 1'b0 : __s2_found)) : __s2_found;
  wire [7:0] __s3_hits_1 = 8'd0;
  wire [7:0] n524 = table__valid >> 1'b0;
  wire [7:0] n530 = {__s3_hits_1[7:1], ((n524[0]) & (table__keys[15:0] == _local0_k_r))};
  wire [7:0] n532 = table__valid >> 1'b1;
  wire [7:0] n539 = {n530[7:2], ((n532[0]) & (table__keys[31:16] == _local0_k_r)), n530[0]};
  wire [7:0] n541 = table__valid >> 2'd2;
  wire [7:0] n548 = {n539[7:3], ((n541[0]) & (table__keys[47:32] == _local0_k_r)), n539[1:0]};
  wire [7:0] n550 = table__valid >> 2'd3;
  wire [7:0] n557 = {n548[7:4], ((n550[0]) & (table__keys[63:48] == _local0_k_r)), n548[2:0]};
  wire [7:0] n559 = table__valid >> 3'd4;
  wire [7:0] n566 = {n557[7:5], ((n559[0]) & (table__keys[79:64] == _local0_k_r)), n557[3:0]};
  wire [7:0] n568 = table__valid >> 3'd5;
  wire [7:0] n575 = {n566[7:6], ((n568[0]) & (table__keys[95:80] == _local0_k_r)), n566[4:0]};
  wire [7:0] n577 = table__valid >> 3'd6;
  wire [7:0] n584 = {n575[7], ((n577[0]) & (table__keys[111:96] == _local0_k_r)), n575[5:0]};
  wire [7:0] n586 = table__valid >> 3'd7;
  wire [7:0] n592 = {((n586[0]) & (table__keys[127:112] == _local0_k_r)), n584[6:0]};
  wire n593 = n592[0];
  wire n594 = n592[1];
  wire n595 = n592[2];
  wire n596 = n592[3];
  wire n597 = n592[4];
  wire n598 = n592[5];
  wire n599 = n592[6];
  wire n600 = n592[7];
  wire n601 = n593 | n594;
  wire n604 = n595 | n596;
  wire n607 = n601 | n604;
  wire n612 = n597 | n598;
  wire n615 = n599 | n600;
  wire n618 = n612 | n615;
  wire __s3_found = n607 | n618;
  wire [2:0] __s3_h_idx = {((!n607) & n618), (n607 ? {((!n601) & n604), (n601 ? ((!n593) & n594) : ((!n595) & n596))} : {((!n612) & n615), (n612 ? ((!n597) & n598) : ((!n599) & n600))})};
  wire n628 = !__s3_found;
  wire n632 = !n628;
  wire branch_s7 = n632 ? 1'b1 : (n628 ? 1'b0 : 1'b0);
  wire rsp_take = (((((fire_s2 | fire_s3) | fire_s5) | fire_s6) | fire_s8) | fire_s9) | fire_s10;
  wire [33:0] n679 = in_s10 ? 34'h200000000 : (in_s9 ? 34'h100000000 : (in_s8 ? 34'h200000000 : (in_s6 ? 34'h300000000 : (in_s5 ? 34'h200000000 : (in_s3 ? 34'h100000000 : {2'd0, v_r})))));
  reg [3:0] n713;
  reg [3:0] n719;

  always @* begin
    case (sel_s1)
      1'b1: n713 = 4'd2;
      default: n713 = 4'd3;
    endcase
  end

  always @* begin
    case (sel_s0)
      2'd0: n719 = 4'd1;
      2'd1: n719 = 4'd4;
      2'd2: n719 = 4'd7;
      default: n719 = 4'hA;
    endcase
  end

  assign req_rsalt = req_rsalt_q;
  assign rsp_wsalt = rsp_wsalt_q;
  assign rsp_data = {rsp_e1, rsp_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      table__valid <= 8'd0;
      table__keys <= 128'd0;
      table__vals <= 256'd0;
      state <= 4'd0;
      req_rsalt_q <= 2'd0;
      rsp_e0 <= 34'd0;
      rsp_e1 <= 34'd0;
      rsp_wsalt_q <= 2'd0;
      _local0_k_r <= 16'd0;
      e_r <= 48'd0;
      k_r <= 16'd0;
      v_r <= 32'd0;
      __s1_done <= 1'b0;
      __s1_ret <= 33'd0;
      __s1_hits <= 8'd0;
      __s2_done <= 1'b0;
      __s2_ret <= 1'b0;
      __s2_hits <= 8'd0;
      __s3_done <= 1'b0;
      __s3_ret <= 1'b0;
      __s3_hits <= 8'd0;
    end else begin
      table__valid <= (fire_s10 ? 8'd0 : (in_s7 ? (n632 ? (table__valid & (~(({{7{1'b0}}, 1'b1}) << __s3_h_idx))) : table__valid) : (in_s4 ? (n384 ? (n426 ? (table__valid | (({{7{1'b0}}, 1'b1}) << __s2_free_idx)) : table__valid) : table__valid) : table__valid)));
      table__keys <= (in_s4 ? (n384 ? (n426 ? {((__s2_free_idx == 3'd7) ? __s2_key : table__keys[127:112]), ((__s2_free_idx == 3'd6) ? __s2_key : table__keys[111:96]), ((__s2_free_idx == 3'd5) ? __s2_key : table__keys[95:80]), ((__s2_free_idx == 3'd4) ? __s2_key : table__keys[79:64]), ((__s2_free_idx == 3'd3) ? __s2_key : table__keys[63:48]), ((__s2_free_idx == 3'd2) ? __s2_key : table__keys[47:32]), ((__s2_free_idx == 3'd1) ? __s2_key : table__keys[31:16]), ((__s2_free_idx == 3'd0) ? __s2_key : table__keys[15:0])} : table__keys) : table__keys) : table__keys);
      table__vals <= (in_s4 ? (n384 ? (n426 ? {((__s2_free_idx == 3'd7) ? __s2_val : n383[255:224]), ((__s2_free_idx == 3'd6) ? __s2_val : n383[223:192]), ((__s2_free_idx == 3'd5) ? __s2_val : n383[191:160]), ((__s2_free_idx == 3'd4) ? __s2_val : n383[159:128]), ((__s2_free_idx == 3'd3) ? __s2_val : n383[127:96]), ((__s2_free_idx == 3'd2) ? __s2_val : n383[95:64]), ((__s2_free_idx == 3'd1) ? __s2_val : n383[63:32]), ((__s2_free_idx == 3'd0) ? __s2_val : n383[31:0])} : n383) : n383) : table__vals);
      state <= (((((((((((fire_s0 | in_s1) | fire_s2) | fire_s3) | in_s4) | fire_s5) | fire_s6) | in_s7) | fire_s8) | fire_s9) | fire_s10) ? (fire_s0 ? n719 : (in_s1 ? n713 : (fire_s2 ? 4'd0 : (fire_s3 ? 4'd0 : (in_s4 ? (branch_s4 ? 4'd5 : 4'd6) : (fire_s5 ? 4'd0 : (fire_s6 ? 4'd0 : (in_s7 ? (branch_s7 ? 4'd8 : 4'd9) : (fire_s8 ? 4'd0 : (fire_s9 ? 4'd0 : (fire_s10 ? 4'd0 : 4'd0))))))))))) : state);
      req_rsalt_q <= (fire_s0 ? (req_rsalt_q ^ (req_ridx ? 2'd2 : 2'd1)) : req_rsalt_q);
      rsp_e0 <= ((rsp_take & (!rsp_widx)) ? n679 : rsp_e0);
      rsp_e1 <= ((rsp_take & rsp_widx) ? n679 : rsp_e1);
      rsp_wsalt_q <= (rsp_take ? (rsp_wsalt_q ^ (rsp_widx ? 2'd2 : 2'd1)) : rsp_wsalt_q);
      _local0_k_r <= (fire_s0 ? _local0_k : _local0_k_r);
      e_r <= (fire_s0 ? req_item[47:0] : e_r);
      k_r <= (fire_s0 ? k : k_r);
      v_r <= (in_s1 ? v : v_r);
      __s1_done <= (in_s1 ? (n216 ? 1'b1 : __s1_found) : __s1_done);
      __s1_ret <= (in_s1 ? __st_expr_0 : __s1_ret);
      __s1_hits <= (in_s1 ? n142 : __s1_hits);
      __s2_done <= (in_s4 ? (n384 ? (n426 ? 1'b1 : n424) : __s2_found) : __s2_done);
      __s2_ret <= (in_s4 ? branch_s4 : __s2_ret);
      __s2_hits <= (in_s4 ? n312 : __s2_hits);
      __s3_done <= (in_s7 ? (n632 ? 1'b1 : n628) : __s3_done);
      __s3_ret <= (in_s7 ? branch_s7 : __s3_ret);
      __s3_hits <= (in_s7 ? n592 : __s3_hits);
    end
  end

endmodule

module cam_lookup_core (
    input         clk,
    input         rst_n,
    input  [1:0]  req_wsalt,
    output [1:0]  req_rsalt,
    input  [99:0] req_data,
    output [1:0]  rsp_wsalt,
    input  [1:0]  rsp_rsalt,
    output [67:0] rsp_data
);

  CamServer__u16__u32__8 u_CamServer__u16__u32__8 (
    .clk       (clk),
    .rst_n     (rst_n),
    .req_wsalt (req_wsalt),
    .req_rsalt (req_rsalt),
    .req_data  (req_data),
    .rsp_wsalt (rsp_wsalt),
    .rsp_rsalt (rsp_rsalt),
    .rsp_data  (rsp_data)
  );

endmodule

module ddl_wport_to_salt_50 (
    input         clk,
    input         rst_n,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [99:0] o_data,
    output        can_receive,
    input         receive_en,
    input  [49:0] data_write_in
);

  reg [49:0] o_e0;
  reg [49:0] o_e1;
  reg [1:0] o_wsalt_q;

  wire o_widx = o_wsalt_q[0] ^ o_wsalt_q[1];
  wire o_full = o_wsalt_q == (~o_rsalt);
  wire room = !o_full;
  wire push = receive_en & room;

  assign can_receive = room;
  assign o_data = {o_e1, o_e0};
  assign o_wsalt = o_wsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      o_e0 <= 50'd0;
      o_e1 <= 50'd0;
      o_wsalt_q <= 2'd0;
    end else begin
      o_e0 <= ((push & (!o_widx)) ? data_write_in : o_e0);
      o_e1 <= ((push & o_widx) ? data_write_in : o_e1);
      o_wsalt_q <= (push ? (o_wsalt_q ^ (o_widx ? 2'd2 : 2'd1)) : o_wsalt_q);
    end
  end

endmodule

module ddl_salt_to_rport_34 (
    input         clk,
    input         rst_n,
    input  [1:0]  i_wsalt,
    output [1:0]  i_rsalt,
    input  [67:0] i_data,
    output        has_data,
    input         drop_item,
    output [33:0] data_read_out
);

  reg [1:0] rsalt_q;

  wire i_empty = i_wsalt == rsalt_q;
  wire has_item = !i_empty;
  wire i_ridx = rsalt_q[0] ^ rsalt_q[1];
  wire [33:0] i_item = i_ridx ? i_data[67:34] : i_data[33:0];
  wire take = has_item & drop_item;

  assign data_read_out = i_item;
  assign has_data = has_item;
  assign i_rsalt = rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      rsalt_q <= 2'd0;
    end else begin
      rsalt_q <= (take ? (rsalt_q ^ (i_ridx ? 2'd2 : 2'd1)) : rsalt_q);
    end
  end

endmodule

module cam_lookup (
    input         clk,
    input         rst_n,
    output        req_can_receive,
    input         req_receive_en,
    input  [49:0] req_data_write_in,
    output        rsp_has_data,
    input         rsp_drop_item,
    output [33:0] rsp_data_read_out
);

  wire [1:0] req_wsalt;
  wire [1:0] req_rsalt;
  wire [99:0] req_data;
  wire [1:0] rsp_wsalt;
  wire [1:0] rsp_rsalt;
  wire [67:0] rsp_data;

  ddl_wport_to_salt_50 u_req_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (req_wsalt),
    .o_rsalt       (req_rsalt),
    .o_data        (req_data),
    .can_receive   (req_can_receive),
    .receive_en    (req_receive_en),
    .data_write_in (req_data_write_in)
  );

  ddl_salt_to_rport_34 u_rsp_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .i_wsalt       (rsp_wsalt),
    .i_rsalt       (rsp_rsalt),
    .i_data        (rsp_data),
    .has_data      (rsp_has_data),
    .drop_item     (rsp_drop_item),
    .data_read_out (rsp_data_read_out)
  );

  cam_lookup_core u_cam_lookup_core (
    .clk       (clk),
    .rst_n     (rst_n),
    .req_wsalt (req_wsalt),
    .req_rsalt (req_rsalt),
    .req_data  (req_data),
    .rsp_wsalt (rsp_wsalt),
    .rsp_rsalt (rsp_rsalt),
    .rsp_data  (rsp_data)
  );

endmodule
