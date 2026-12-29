// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/priority_scheduler.ddl -o examples/priority_scheduler.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module HeapServer__u16__u16__16 (
    input         clk,
    input         rst_n,
    input  [1:0]  req_wsalt,
    output [1:0]  req_rsalt,
    input  [67:0] req_data,
    output [1:0]  rsp_wsalt,
    input  [1:0]  rsp_rsalt,
    output [67:0] rsp_data
);

  reg [31:0] heap__root;
  reg [4:0] heap__count;
  reg [5:0] state;
  reg [1:0] req_rsalt_q;
  reg [33:0] rsp_e0;
  reg [33:0] rsp_e1;
  reg [1:0] rsp_wsalt_q;
  reg rd_valid_s12;
  reg rd_valid_s23;
  reg rd_valid_s27;
  reg rd_valid_s29;
  reg [31:0] e_r;
  reg [15:0] __s0_key_r;
  reg [15:0] __s0_val_r;
  reg [31:0] __s0_entry_r;
  reg [31:0] __s0_p_entry_r;
  reg [5:0] __s0_parent_r;
  reg [31:0] _local0_e_r;
  reg [4:0] __s3_new_len_r;
  reg [31:0] __s3_top_r;
  reg [31:0] __s3_last_r;
  reg [5:0] __s3_limit_r;
  reg [5:0] __s3_left_idx_r;
  reg [31:0] __s3_left_e_r;
  reg [5:0] __s3_right_idx_r;
  reg [31:0] __s3_right_e_r;
  reg [31:0] _local4_e_r;
  reg __s0_ret;
  reg [5:0] __s0_cur;
  reg [32:0] __s3_ret;
  reg [5:0] __s3_cur;
  reg [5:0] __s3_best_idx;
  reg [31:0] __s3_best_e;
  reg __s6_done;
  reg [32:0] __s6_ret;

  reg [31:0] heap__mem [0:15];
  reg [31:0] heap__mem_q;

  wire req_empty = req_wsalt == req_rsalt_q;
  wire req_ridx = req_rsalt_q[0] ^ req_rsalt_q[1];
  wire [33:0] req_item = req_ridx ? req_data[67:34] : req_data[33:0];
  wire rsp_full = rsp_wsalt_q == (~rsp_rsalt);
  wire n25 = !rsp_full;
  wire rsp_widx = rsp_wsalt_q[0] ^ rsp_wsalt_q[1];
  wire in_s0 = state == 6'd0;
  wire in_s1 = state == 6'd1;
  wire in_s2 = state == 6'd2;
  wire in_s3 = state == 6'd3;
  wire in_s4 = state == 6'd4;
  wire in_s5 = state == 6'd5;
  wire in_s6 = state == 6'd6;
  wire in_s7 = state == 6'd7;
  wire in_s8 = state == 6'd8;
  wire in_s9 = state == 6'd9;
  wire in_s10 = state == 6'hA;
  wire in_s11 = state == 6'hB;
  wire in_s12 = state == 6'hC;
  wire in_s13 = state == 6'hD;
  wire in_s14 = state == 6'hE;
  wire in_s15 = state == 6'hF;
  wire in_s16 = state == 6'h10;
  wire in_s17 = state == 6'h11;
  wire in_s18 = state == 6'h12;
  wire in_s19 = state == 6'h13;
  wire in_s20 = state == 6'h14;
  wire in_s21 = state == 6'h15;
  wire in_s22 = state == 6'h16;
  wire in_s23 = state == 6'h17;
  wire in_s24 = state == 6'h18;
  wire in_s25 = state == 6'h19;
  wire in_s26 = state == 6'h1A;
  wire in_s27 = state == 6'h1B;
  wire in_s28 = state == 6'h1C;
  wire in_s29 = state == 6'h1D;
  wire in_s30 = state == 6'h1E;
  wire in_s31 = state == 6'h1F;
  wire in_s32 = state == 6'h20;
  wire in_s33 = state == 6'h21;
  wire in_s34 = state == 6'h22;
  wire in_s35 = state == 6'h23;
  wire in_s36 = state == 6'h24;
  wire fire_s0 = in_s0 & (!req_empty);
  wire fire_s5 = in_s5 & n25;
  wire fire_s6 = in_s6 & n25;
  wire fire_s19 = in_s19 & n25;
  wire fire_s20 = in_s20 & n25;
  wire fire_s34 = in_s34 & n25;
  wire fire_s35 = in_s35 & n25;
  wire fire_s36 = in_s36 & n25;
  wire [1:0] sel_s0 = req_item[33:32];
  wire [15:0] __s0_key = e_r[31:16];
  wire [15:0] __s0_val = e_r[15:0];
  wire branch_s2 = heap__count == 5'h10;
  wire [31:0] __s0_entry = {__s0_key_r, __s0_val_r};
  wire branch_s7 = heap__count == 5'd0;
  wire [5:0] __s0_cur_1 = {{1{1'b0}}, heap__count};
  wire branch_s10 = __s0_cur == 6'd0;
  wire [5:0] __s0_parent = (__s0_cur - 6'd1) >> 1'b1;
  wire [31:0] n166 = heap__mem_q;
  wire [31:0] __s0_p_entry_live = rd_valid_s12 ? n166 : __s0_p_entry_r;
  wire branch_s13 = __s0_entry_r[31:16] < __s0_p_entry_live[31:16];
  wire branch_s16 = heap__count == 5'd0;
  wire [4:0] __s3_new_len = heap__count - 5'd1;
  wire branch_s21 = __s3_new_len == 5'd0;
  wire [31:0] n227 = heap__mem_q;
  wire [31:0] __s3_last_live = rd_valid_s23 ? n227 : __s3_last_r;
  wire [5:0] __s3_limit = {{1{1'b0}}, __s3_new_len_r};
  wire [5:0] __s3_left_idx = (__s3_cur << 1'b1) + 6'd1;
  wire branch_s25 = __s3_left_idx >= __s3_limit_r;
  wire [31:0] n249 = heap__mem_q;
  wire [31:0] __s3_left_e_live = rd_valid_s27 ? n249 : __s3_left_e_r;
  wire [5:0] __s3_right_idx = __s3_left_idx_r + 6'd1;
  wire branch_s28 = __s3_right_idx < __s3_limit_r;
  wire [31:0] n265 = heap__mem_q;
  wire [31:0] __s3_right_e_live = rd_valid_s29 ? n265 : __s3_right_e_r;
  wire n273 = __s3_right_e_live[31:16] < __s3_left_e_live[31:16];
  wire branch_s31 = __s3_best_e[31:16] < __s3_last_live[31:16];
  wire sel_s18 = __s3_ret[32];
  wire __st_expr_7 = heap__count == 5'd0;
  wire n323 = !__st_expr_7;
  wire [32:0] _local2_res = n323 ? {1'b1, heap__root} : (__st_expr_7 ? 33'd0 : 33'd0);
  wire sel_s33 = _local2_res[32];
  wire rsp_take = (((((fire_s5 | fire_s6) | fire_s19) | fire_s20) | fire_s34) | fire_s35) | fire_s36;
  wire [33:0] n373 = in_s36 ? 34'h200000000 : (in_s35 ? 34'h100000000 : (in_s34 ? {2'd0, _local4_e_r} : (in_s20 ? 34'h100000000 : (in_s19 ? {2'd0, _local0_e_r} : (in_s6 ? 34'h300000000 : 34'h200000000)))));
  reg [5:0] n405;
  reg [5:0] n445;
  reg [5:0] n497;
  wire n590 = ((in_s12 | in_s23) | in_s27) | in_s29;
  wire [3:0] n591 = in_s29 ? (__s3_right_idx_r[3:0]) : (in_s27 ? (__s3_left_idx_r[3:0]) : (in_s23 ? (__s3_new_len_r[3:0]) : (__s0_parent[3:0])));

  always @* begin
    case (sel_s33)
      1'b1: n405 = 6'h22;
      default: n405 = 6'h23;
    endcase
  end

  always @* begin
    case (sel_s18)
      1'b1: n445 = 6'h13;
      default: n445 = 6'h14;
    endcase
  end

  always @* begin
    case (sel_s0)
      2'd0: n497 = 6'd1;
      2'd1: n497 = 6'hF;
      2'd2: n497 = 6'h21;
      default: n497 = 6'h24;
    endcase
  end

  assign req_rsalt = req_rsalt_q;
  assign rsp_wsalt = rsp_wsalt_q;
  assign rsp_data = {rsp_e1, rsp_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      heap__root <= 32'd0;
      heap__count <= 5'd0;
      state <= 6'd0;
      req_rsalt_q <= 2'd0;
      rsp_e0 <= 34'd0;
      rsp_e1 <= 34'd0;
      rsp_wsalt_q <= 2'd0;
      rd_valid_s12 <= 1'b0;
      rd_valid_s23 <= 1'b0;
      rd_valid_s27 <= 1'b0;
      rd_valid_s29 <= 1'b0;
      e_r <= 32'd0;
      __s0_key_r <= 16'd0;
      __s0_val_r <= 16'd0;
      __s0_entry_r <= 32'd0;
      __s0_p_entry_r <= 32'd0;
      __s0_parent_r <= 6'd0;
      _local0_e_r <= 32'd0;
      __s3_new_len_r <= 5'd0;
      __s3_top_r <= 32'd0;
      __s3_last_r <= 32'd0;
      __s3_limit_r <= 6'd0;
      __s3_left_idx_r <= 6'd0;
      __s3_left_e_r <= 32'd0;
      __s3_right_idx_r <= 6'd0;
      __s3_right_e_r <= 32'd0;
      _local4_e_r <= 32'd0;
      __s0_ret <= 1'b0;
      __s0_cur <= 6'd0;
      __s3_ret <= 33'd0;
      __s3_cur <= 6'd0;
      __s3_best_idx <= 6'd0;
      __s3_best_e <= 32'd0;
      __s6_done <= 1'b0;
      __s6_ret <= 33'd0;
    end else begin
      heap__root <= (in_s26 ? ((__s3_cur == 6'd0) ? __s3_last_live : heap__root) : (in_s32 ? ((__s3_cur == 6'd0) ? __s3_best_e : heap__root) : (in_s11 ? ((__s0_cur == 6'd0) ? __s0_entry_r : heap__root) : (in_s8 ? __s0_entry_r : heap__root))));
      heap__count <= (fire_s36 ? 5'd0 : (in_s21 ? __s3_new_len : (in_s9 ? (heap__count + 5'd1) : (in_s8 ? 5'd1 : heap__count))));
      state <= (((((((((((((((((((((((((((((((((((((fire_s0 | in_s1) | in_s2) | in_s3) | in_s4) | fire_s5) | fire_s6) | in_s7) | in_s8) | in_s9) | in_s10) | in_s11) | in_s12) | in_s13) | in_s14) | in_s15) | in_s16) | in_s17) | in_s18) | fire_s19) | fire_s20) | in_s21) | in_s22) | in_s23) | in_s24) | in_s25) | in_s26) | in_s27) | in_s28) | in_s29) | in_s30) | in_s31) | in_s32) | in_s33) | fire_s34) | fire_s35) | fire_s36) ? (fire_s0 ? n497 : (in_s1 ? 6'd2 : (in_s2 ? (branch_s2 ? 6'd3 : 6'd7) : (in_s3 ? 6'd4 : (in_s4 ? (__s0_ret ? 6'd5 : 6'd6) : (fire_s5 ? 6'd0 : (fire_s6 ? 6'd0 : (in_s7 ? (branch_s7 ? 6'd8 : 6'd9) : (in_s8 ? 6'd4 : (in_s9 ? 6'hA : (in_s10 ? (branch_s10 ? 6'hB : 6'hC) : (in_s11 ? 6'd4 : (in_s12 ? 6'hD : (in_s13 ? (branch_s13 ? 6'hE : 6'hB) : (in_s14 ? 6'hA : (in_s15 ? 6'h10 : (in_s16 ? (branch_s16 ? 6'h11 : 6'h15) : (in_s17 ? 6'h12 : (in_s18 ? n445 : (fire_s19 ? 6'd0 : (fire_s20 ? 6'd0 : (in_s21 ? (branch_s21 ? 6'h16 : 6'h17) : (in_s22 ? 6'h12 : (in_s23 ? 6'h18 : (in_s24 ? 6'h19 : (in_s25 ? (branch_s25 ? 6'h1A : 6'h1B) : (in_s26 ? 6'h12 : (in_s27 ? 6'h1C : (in_s28 ? (branch_s28 ? 6'h1D : 6'h1F) : (in_s29 ? 6'h1E : (in_s30 ? 6'h1F : (in_s31 ? (branch_s31 ? 6'h20 : 6'h1A) : (in_s32 ? 6'h19 : (in_s33 ? n405 : (fire_s34 ? 6'd0 : (fire_s35 ? 6'd0 : (fire_s36 ? 6'd0 : 6'd0))))))))))))))))))))))))))))))))))))) : state);
      req_rsalt_q <= (fire_s0 ? (req_rsalt_q ^ (req_ridx ? 2'd2 : 2'd1)) : req_rsalt_q);
      rsp_e0 <= ((rsp_take & (!rsp_widx)) ? n373 : rsp_e0);
      rsp_e1 <= ((rsp_take & rsp_widx) ? n373 : rsp_e1);
      rsp_wsalt_q <= (rsp_take ? (rsp_wsalt_q ^ (rsp_widx ? 2'd2 : 2'd1)) : rsp_wsalt_q);
      rd_valid_s12 <= in_s12;
      rd_valid_s23 <= in_s23;
      rd_valid_s27 <= in_s27;
      rd_valid_s29 <= in_s29;
      e_r <= (fire_s0 ? req_item[31:0] : e_r);
      __s0_key_r <= (in_s1 ? __s0_key : __s0_key_r);
      __s0_val_r <= (in_s1 ? __s0_val : __s0_val_r);
      __s0_entry_r <= (in_s7 ? __s0_entry : __s0_entry_r);
      __s0_p_entry_r <= (rd_valid_s12 ? n166 : __s0_p_entry_r);
      __s0_parent_r <= (in_s12 ? __s0_parent : __s0_parent_r);
      _local0_e_r <= (in_s18 ? __s3_ret[31:0] : _local0_e_r);
      __s3_new_len_r <= (in_s21 ? __s3_new_len : __s3_new_len_r);
      __s3_top_r <= (in_s21 ? heap__root : __s3_top_r);
      __s3_last_r <= (rd_valid_s23 ? n227 : __s3_last_r);
      __s3_limit_r <= (in_s24 ? __s3_limit : __s3_limit_r);
      __s3_left_idx_r <= (in_s25 ? __s3_left_idx : __s3_left_idx_r);
      __s3_left_e_r <= (rd_valid_s27 ? n249 : __s3_left_e_r);
      __s3_right_idx_r <= (in_s28 ? __s3_right_idx : __s3_right_idx_r);
      __s3_right_e_r <= (rd_valid_s29 ? n265 : __s3_right_e_r);
      _local4_e_r <= (in_s33 ? _local2_res[31:0] : _local4_e_r);
      __s0_ret <= (in_s11 ? 1'b1 : (in_s8 ? 1'b1 : (in_s3 ? 1'b0 : (in_s1 ? 1'b0 : __s0_ret))));
      __s0_cur <= (in_s14 ? __s0_parent_r : (in_s9 ? __s0_cur_1 : __s0_cur));
      __s3_ret <= (in_s26 ? {1'b1, __s3_top_r} : (in_s22 ? {1'b1, __s3_top_r} : (in_s17 ? 33'd0 : (in_s15 ? 33'd0 : __s3_ret))));
      __s3_cur <= (in_s32 ? __s3_best_idx : (in_s24 ? 6'd0 : __s3_cur));
      __s3_best_idx <= (in_s30 ? (n273 ? __s3_right_idx_r : __s3_best_idx) : (in_s28 ? __s3_left_idx_r : __s3_best_idx));
      __s3_best_e <= (in_s30 ? (n273 ? __s3_right_e_live : __s3_best_e) : (in_s28 ? __s3_left_e_live : __s3_best_e));
      __s6_done <= (in_s33 ? (n323 ? 1'b1 : __st_expr_7) : __s6_done);
      __s6_ret <= (in_s33 ? _local2_res : __s6_ret);
    end
  end

  // heap__mem [0:15] -- block RAM: one sync write port, sync reads
  always @(posedge clk) begin
    if (((((in_s8 | in_s14) | in_s11) | in_s32) | in_s26)) begin
      heap__mem[(in_s26 ? (__s3_cur[3:0]) : (in_s32 ? (__s3_cur[3:0]) : (in_s11 ? (__s0_cur[3:0]) : (in_s14 ? (__s0_cur[3:0]) : (in_s8 ? 4'd0 : 4'd0)))))] <= (in_s26 ? __s3_last_live : (in_s32 ? __s3_best_e : (in_s11 ? __s0_entry_r : (in_s14 ? __s0_p_entry_live : (in_s8 ? __s0_entry_r : 32'd0)))));
    end
    if (n590) heap__mem_q <= heap__mem[n591];
  end

endmodule

module priority_scheduler_core (
    input         clk,
    input         rst_n,
    input  [1:0]  req_wsalt,
    output [1:0]  req_rsalt,
    input  [67:0] req_data,
    output [1:0]  rsp_wsalt,
    input  [1:0]  rsp_rsalt,
    output [67:0] rsp_data
);

  HeapServer__u16__u16__16 u_HeapServer__u16__u16__16 (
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

module ddl_wport_to_salt_34 (
    input         clk,
    input         rst_n,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [67:0] o_data,
    output        can_receive,
    input         receive_en,
    input  [33:0] data_write_in
);

  reg [33:0] o_e0;
  reg [33:0] o_e1;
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
      o_e0 <= 34'd0;
      o_e1 <= 34'd0;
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

module priority_scheduler (
    input         clk,
    input         rst_n,
    output        req_can_receive,
    input         req_receive_en,
    input  [33:0] req_data_write_in,
    output        rsp_has_data,
    input         rsp_drop_item,
    output [33:0] rsp_data_read_out
);

  wire [1:0] req_wsalt;
  wire [1:0] req_rsalt;
  wire [67:0] req_data;
  wire [1:0] rsp_wsalt;
  wire [1:0] rsp_rsalt;
  wire [67:0] rsp_data;

  ddl_wport_to_salt_34 u_req_adapt (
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

  priority_scheduler_core u_priority_scheduler_core (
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
