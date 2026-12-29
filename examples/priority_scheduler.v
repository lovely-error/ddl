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

  reg [31:0] v_heap__root;
  reg [4:0] v_heap__count;
  reg [5:0] v_state;
  reg [1:0] v_req_rsalt_q;
  reg [33:0] v_rsp_e0;
  reg [33:0] v_rsp_e1;
  reg [1:0] v_rsp_wsalt_q;
  reg v_rd_valid_s12;
  reg v_rd_valid_s23;
  reg v_rd_valid_s27;
  reg v_rd_valid_s29;
  reg [31:0] v_e_r;
  reg [15:0] v___s0_key_r;
  reg [15:0] v___s0_val_r;
  reg [31:0] v___s0_entry_r;
  reg [31:0] v___s0_p_entry_r;
  reg [5:0] v___s0_parent_r;
  reg [31:0] v__local0_e_r;
  reg [4:0] v___s3_new_len_r;
  reg [31:0] v___s3_top_r;
  reg [31:0] v___s3_last_r;
  reg [5:0] v___s3_limit_r;
  reg [5:0] v___s3_left_idx_r;
  reg [31:0] v___s3_left_e_r;
  reg [5:0] v___s3_right_idx_r;
  reg [31:0] v___s3_right_e_r;
  reg [31:0] v__local2_e_r;
  reg v___s0_ret;
  reg [5:0] v___s0_cur;
  reg [32:0] v___s3_ret;
  reg [5:0] v___s3_cur;
  reg [31:0] v___s3_best_e;
  reg [5:0] v___s3_best_idx;
  reg v___s6_done;
  reg [32:0] v___s6_ret;

  reg [31:0] v_heap__mem [0:15];
  reg [31:0] v_heap__mem_q;

  wire v_req_empty = req_wsalt == v_req_rsalt_q;
  wire v_req_ridx = v_req_rsalt_q[0] ^ v_req_rsalt_q[1];
  wire [33:0] v_req_item = v_req_ridx ? req_data[67:34] : req_data[33:0];
  wire v_rsp_full = v_rsp_wsalt_q == (~rsp_rsalt);
  wire w_23 = !v_rsp_full;
  wire v_rsp_widx = v_rsp_wsalt_q[0] ^ v_rsp_wsalt_q[1];
  wire v_in_s0 = v_state == 6'd0;
  wire v_in_s1 = v_state == 6'd1;
  wire v_in_s2 = v_state == 6'd2;
  wire v_in_s3 = v_state == 6'd3;
  wire v_in_s4 = v_state == 6'd4;
  wire v_in_s5 = v_state == 6'd5;
  wire v_in_s6 = v_state == 6'd6;
  wire v_in_s7 = v_state == 6'd7;
  wire v_in_s8 = v_state == 6'd8;
  wire v_in_s9 = v_state == 6'd9;
  wire v_in_s10 = v_state == 6'hA;
  wire v_in_s11 = v_state == 6'hB;
  wire v_in_s12 = v_state == 6'hC;
  wire v_in_s13 = v_state == 6'hD;
  wire v_in_s14 = v_state == 6'hE;
  wire v_in_s15 = v_state == 6'hF;
  wire v_in_s16 = v_state == 6'h10;
  wire v_in_s17 = v_state == 6'h11;
  wire v_in_s18 = v_state == 6'h12;
  wire v_in_s19 = v_state == 6'h13;
  wire v_in_s20 = v_state == 6'h14;
  wire v_in_s21 = v_state == 6'h15;
  wire v_in_s22 = v_state == 6'h16;
  wire v_in_s23 = v_state == 6'h17;
  wire v_in_s24 = v_state == 6'h18;
  wire v_in_s25 = v_state == 6'h19;
  wire v_in_s26 = v_state == 6'h1A;
  wire v_in_s27 = v_state == 6'h1B;
  wire v_in_s28 = v_state == 6'h1C;
  wire v_in_s29 = v_state == 6'h1D;
  wire v_in_s30 = v_state == 6'h1E;
  wire v_in_s31 = v_state == 6'h1F;
  wire v_in_s32 = v_state == 6'h20;
  wire v_in_s33 = v_state == 6'h21;
  wire v_in_s34 = v_state == 6'h22;
  wire v_in_s35 = v_state == 6'h23;
  wire v_in_s36 = v_state == 6'h24;
  wire v_fire_s0 = v_in_s0 & (!v_req_empty);
  wire v_fire_s5 = v_in_s5 & w_23;
  wire v_fire_s6 = v_in_s6 & w_23;
  wire v_fire_s19 = v_in_s19 & w_23;
  wire v_fire_s20 = v_in_s20 & w_23;
  wire v_fire_s34 = v_in_s34 & w_23;
  wire v_fire_s35 = v_in_s35 & w_23;
  wire v_fire_s36 = v_in_s36 & w_23;
  wire [1:0] v_sel_s0 = v_req_item[33:32];
  wire [31:0] v_e = v_req_item[31:0];
  wire [15:0] v___s0_key = v_e_r[31:16];
  wire [15:0] v___s0_val = v_e_r[15:0];
  wire v_branch_s2 = v_heap__count == 5'h10;
  wire [31:0] v___s0_entry = {v___s0_key_r, v___s0_val_r};
  wire v_branch_s7 = v_heap__count == 5'd0;
  wire [5:0] v___s0_cur_1 = {{1{1'b0}}, v_heap__count};
  wire v_branch_s10 = v___s0_cur == 6'd0;
  wire [5:0] v___s0_parent = (v___s0_cur - 6'd1) >> 1'b1;
  wire [31:0] w_158 = v_heap__mem_q;
  wire [31:0] v___s0_p_entry_live = v_rd_valid_s12 ? w_158 : v___s0_p_entry_r;
  wire v_branch_s13 = v___s0_entry_r[31:16] < v___s0_p_entry_live[31:16];
  wire v_branch_s16 = v_heap__count == 5'd0;
  wire [4:0] v___s3_new_len = v_heap__count - 5'd1;
  wire v_branch_s21 = v___s3_new_len == 5'd0;
  wire [31:0] w_216 = v_heap__mem_q;
  wire [31:0] v___s3_last_live = v_rd_valid_s23 ? w_216 : v___s3_last_r;
  wire [5:0] v___s3_limit = {{1{1'b0}}, v___s3_new_len_r};
  wire [5:0] v___s3_left_idx = (v___s3_cur << 1'b1) + 6'd1;
  wire v_branch_s25 = v___s3_left_idx >= v___s3_limit_r;
  wire [31:0] w_237 = v_heap__mem_q;
  wire [31:0] v___s3_left_e_live = v_rd_valid_s27 ? w_237 : v___s3_left_e_r;
  wire [5:0] v___s3_right_idx = v___s3_left_idx_r + 6'd1;
  wire v_branch_s28 = v___s3_right_idx < v___s3_limit_r;
  wire [31:0] w_252 = v_heap__mem_q;
  wire [31:0] v___s3_right_e_live = v_rd_valid_s29 ? w_252 : v___s3_right_e_r;
  wire w_260 = v___s3_right_e_live[31:16] < v___s3_left_e_live[31:16];
  wire v_branch_s31 = v___s3_best_e[31:16] < v___s3_last_live[31:16];
  wire v_sel_s18 = v___s3_ret[32];
  wire [31:0] v__local0_e = v___s3_ret[31:0];
  wire v___st_expr_7 = v_heap__count == 5'd0;
  wire w_309 = !v___st_expr_7;
  wire [32:0] v__local1_res = w_309 ? {1'b1, v_heap__root} : (v___st_expr_7 ? 33'd0 : 33'd0);
  wire v_sel_s33 = v__local1_res[32];
  wire [31:0] v__local2_e = v__local1_res[31:0];
  wire v_rsp_take = (((((v_fire_s5 | v_fire_s6) | v_fire_s19) | v_fire_s20) | v_fire_s34) | v_fire_s35) | v_fire_s36;
  wire [33:0] w_358 = v_in_s36 ? 34'h200000000 : (v_in_s35 ? 34'h100000000 : (v_in_s34 ? {2'd0, v__local2_e_r} : (v_in_s20 ? 34'h100000000 : (v_in_s19 ? {2'd0, v__local0_e_r} : (v_in_s6 ? 34'h300000000 : 34'h200000000)))));
  reg [5:0] w_390;
  reg [5:0] w_430;
  reg [5:0] w_482;
  wire w_575 = ((v_in_s12 | v_in_s23) | v_in_s27) | v_in_s29;
  wire [3:0] w_576 = v_in_s29 ? (v___s3_right_idx_r[3:0]) : (v_in_s27 ? (v___s3_left_idx_r[3:0]) : (v_in_s23 ? (v___s3_new_len_r[3:0]) : (v___s0_parent[3:0])));

  always @* begin
    case (v_sel_s33)
      1'b1: w_390 = 6'h22;
      default: w_390 = 6'h23;
    endcase
  end

  always @* begin
    case (v_sel_s18)
      1'b1: w_430 = 6'h13;
      default: w_430 = 6'h14;
    endcase
  end

  always @* begin
    case (v_sel_s0)
      2'd0: w_482 = 6'd1;
      2'd1: w_482 = 6'hF;
      2'd2: w_482 = 6'h21;
      default: w_482 = 6'h24;
    endcase
  end

  assign req_rsalt = v_req_rsalt_q;
  assign rsp_wsalt = v_rsp_wsalt_q;
  assign rsp_data = {v_rsp_e1, v_rsp_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      v_heap__root <= 32'd0;
      v_heap__count <= 5'd0;
      v_state <= 6'd0;
      v_req_rsalt_q <= 2'd0;
      v_rsp_e0 <= 34'd0;
      v_rsp_e1 <= 34'd0;
      v_rsp_wsalt_q <= 2'd0;
      v_rd_valid_s12 <= 1'b0;
      v_rd_valid_s23 <= 1'b0;
      v_rd_valid_s27 <= 1'b0;
      v_rd_valid_s29 <= 1'b0;
      v_e_r <= 32'd0;
      v___s0_key_r <= 16'd0;
      v___s0_val_r <= 16'd0;
      v___s0_entry_r <= 32'd0;
      v___s0_p_entry_r <= 32'd0;
      v___s0_parent_r <= 6'd0;
      v__local0_e_r <= 32'd0;
      v___s3_new_len_r <= 5'd0;
      v___s3_top_r <= 32'd0;
      v___s3_last_r <= 32'd0;
      v___s3_limit_r <= 6'd0;
      v___s3_left_idx_r <= 6'd0;
      v___s3_left_e_r <= 32'd0;
      v___s3_right_idx_r <= 6'd0;
      v___s3_right_e_r <= 32'd0;
      v__local2_e_r <= 32'd0;
      v___s0_ret <= 1'b0;
      v___s0_cur <= 6'd0;
      v___s3_ret <= 33'd0;
      v___s3_cur <= 6'd0;
      v___s3_best_e <= 32'd0;
      v___s3_best_idx <= 6'd0;
      v___s6_done <= 1'b0;
      v___s6_ret <= 33'd0;
    end else begin
      v_heap__root <= (v_in_s26 ? ((v___s3_cur == 6'd0) ? v___s3_last_live : v_heap__root) : (v_in_s32 ? ((v___s3_cur == 6'd0) ? v___s3_best_e : v_heap__root) : (v_in_s11 ? ((v___s0_cur == 6'd0) ? v___s0_entry_r : v_heap__root) : (v_in_s8 ? v___s0_entry_r : v_heap__root))));
      v_heap__count <= (v_fire_s36 ? 5'd0 : (v_in_s21 ? v___s3_new_len : (v_in_s9 ? (v_heap__count + 5'd1) : (v_in_s8 ? 5'd1 : v_heap__count))));
      v_state <= (((((((((((((((((((((((((((((((((((((v_fire_s0 | v_in_s1) | v_in_s2) | v_in_s3) | v_in_s4) | v_fire_s5) | v_fire_s6) | v_in_s7) | v_in_s8) | v_in_s9) | v_in_s10) | v_in_s11) | v_in_s12) | v_in_s13) | v_in_s14) | v_in_s15) | v_in_s16) | v_in_s17) | v_in_s18) | v_fire_s19) | v_fire_s20) | v_in_s21) | v_in_s22) | v_in_s23) | v_in_s24) | v_in_s25) | v_in_s26) | v_in_s27) | v_in_s28) | v_in_s29) | v_in_s30) | v_in_s31) | v_in_s32) | v_in_s33) | v_fire_s34) | v_fire_s35) | v_fire_s36) ? (v_fire_s0 ? w_482 : (v_in_s1 ? 6'd2 : (v_in_s2 ? (v_branch_s2 ? 6'd3 : 6'd7) : (v_in_s3 ? 6'd4 : (v_in_s4 ? (v___s0_ret ? 6'd5 : 6'd6) : (v_fire_s5 ? 6'd0 : (v_fire_s6 ? 6'd0 : (v_in_s7 ? (v_branch_s7 ? 6'd8 : 6'd9) : (v_in_s8 ? 6'd4 : (v_in_s9 ? 6'hA : (v_in_s10 ? (v_branch_s10 ? 6'hB : 6'hC) : (v_in_s11 ? 6'd4 : (v_in_s12 ? 6'hD : (v_in_s13 ? (v_branch_s13 ? 6'hE : 6'hB) : (v_in_s14 ? 6'hA : (v_in_s15 ? 6'h10 : (v_in_s16 ? (v_branch_s16 ? 6'h11 : 6'h15) : (v_in_s17 ? 6'h12 : (v_in_s18 ? w_430 : (v_fire_s19 ? 6'd0 : (v_fire_s20 ? 6'd0 : (v_in_s21 ? (v_branch_s21 ? 6'h16 : 6'h17) : (v_in_s22 ? 6'h12 : (v_in_s23 ? 6'h18 : (v_in_s24 ? 6'h19 : (v_in_s25 ? (v_branch_s25 ? 6'h1A : 6'h1B) : (v_in_s26 ? 6'h12 : (v_in_s27 ? 6'h1C : (v_in_s28 ? (v_branch_s28 ? 6'h1D : 6'h1F) : (v_in_s29 ? 6'h1E : (v_in_s30 ? 6'h1F : (v_in_s31 ? (v_branch_s31 ? 6'h20 : 6'h1A) : (v_in_s32 ? 6'h19 : (v_in_s33 ? w_390 : (v_fire_s34 ? 6'd0 : (v_fire_s35 ? 6'd0 : (v_fire_s36 ? 6'd0 : 6'd0))))))))))))))))))))))))))))))))))))) : v_state);
      v_req_rsalt_q <= (v_fire_s0 ? (v_req_rsalt_q ^ (v_req_ridx ? 2'd2 : 2'd1)) : v_req_rsalt_q);
      v_rsp_e0 <= ((v_rsp_take & (!v_rsp_widx)) ? w_358 : v_rsp_e0);
      v_rsp_e1 <= ((v_rsp_take & v_rsp_widx) ? w_358 : v_rsp_e1);
      v_rsp_wsalt_q <= (v_rsp_take ? (v_rsp_wsalt_q ^ (v_rsp_widx ? 2'd2 : 2'd1)) : v_rsp_wsalt_q);
      v_rd_valid_s12 <= v_in_s12;
      v_rd_valid_s23 <= v_in_s23;
      v_rd_valid_s27 <= v_in_s27;
      v_rd_valid_s29 <= v_in_s29;
      v_e_r <= (v_fire_s0 ? v_e : v_e_r);
      v___s0_key_r <= (v_in_s1 ? v___s0_key : v___s0_key_r);
      v___s0_val_r <= (v_in_s1 ? v___s0_val : v___s0_val_r);
      v___s0_entry_r <= (v_in_s7 ? v___s0_entry : v___s0_entry_r);
      v___s0_p_entry_r <= (v_rd_valid_s12 ? w_158 : v___s0_p_entry_r);
      v___s0_parent_r <= (v_in_s12 ? v___s0_parent : v___s0_parent_r);
      v__local0_e_r <= (v_in_s18 ? v__local0_e : v__local0_e_r);
      v___s3_new_len_r <= (v_in_s21 ? v___s3_new_len : v___s3_new_len_r);
      v___s3_top_r <= (v_in_s21 ? v_heap__root : v___s3_top_r);
      v___s3_last_r <= (v_rd_valid_s23 ? w_216 : v___s3_last_r);
      v___s3_limit_r <= (v_in_s24 ? v___s3_limit : v___s3_limit_r);
      v___s3_left_idx_r <= (v_in_s25 ? v___s3_left_idx : v___s3_left_idx_r);
      v___s3_left_e_r <= (v_rd_valid_s27 ? w_237 : v___s3_left_e_r);
      v___s3_right_idx_r <= (v_in_s28 ? v___s3_right_idx : v___s3_right_idx_r);
      v___s3_right_e_r <= (v_rd_valid_s29 ? w_252 : v___s3_right_e_r);
      v__local2_e_r <= (v_in_s33 ? v__local2_e : v__local2_e_r);
      v___s0_ret <= (v_in_s11 ? 1'b1 : (v_in_s8 ? 1'b1 : (v_in_s3 ? 1'b0 : (v_in_s1 ? 1'b0 : v___s0_ret))));
      v___s0_cur <= (v_in_s14 ? v___s0_parent_r : (v_in_s9 ? v___s0_cur_1 : v___s0_cur));
      v___s3_ret <= (v_in_s26 ? {1'b1, v___s3_top_r} : (v_in_s22 ? {1'b1, v___s3_top_r} : (v_in_s17 ? 33'd0 : (v_in_s15 ? 33'd0 : v___s3_ret))));
      v___s3_cur <= (v_in_s32 ? v___s3_best_idx : (v_in_s24 ? 6'd0 : v___s3_cur));
      v___s3_best_e <= (v_in_s30 ? (w_260 ? v___s3_right_e_live : v___s3_best_e) : (v_in_s28 ? v___s3_left_e_live : v___s3_best_e));
      v___s3_best_idx <= (v_in_s30 ? (w_260 ? v___s3_right_idx_r : v___s3_best_idx) : (v_in_s28 ? v___s3_left_idx_r : v___s3_best_idx));
      v___s6_done <= (v_in_s33 ? (w_309 ? 1'b1 : v___st_expr_7) : v___s6_done);
      v___s6_ret <= (v_in_s33 ? v__local1_res : v___s6_ret);
    end
  end

  // v_heap__mem [0:15] -- block RAM: one sync write port, sync reads
  always @(posedge clk) begin
    if (((((v_in_s8 | v_in_s14) | v_in_s11) | v_in_s32) | v_in_s26)) begin
      v_heap__mem[(v_in_s26 ? (v___s3_cur[3:0]) : (v_in_s32 ? (v___s3_cur[3:0]) : (v_in_s11 ? (v___s0_cur[3:0]) : (v_in_s14 ? (v___s0_cur[3:0]) : (v_in_s8 ? 4'd0 : 4'd0)))))] <= (v_in_s26 ? v___s3_last_live : (v_in_s32 ? v___s3_best_e : (v_in_s11 ? v___s0_entry_r : (v_in_s14 ? v___s0_p_entry_live : (v_in_s8 ? v___s0_entry_r : 32'd0)))));
    end
    if (w_575) v_heap__mem_q <= v_heap__mem[w_576];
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

  reg [33:0] v_o_e0;
  reg [33:0] v_o_e1;
  reg [1:0] v_o_wsalt_q;

  wire v_o_widx = v_o_wsalt_q[0] ^ v_o_wsalt_q[1];
  wire v_o_full = v_o_wsalt_q == (~o_rsalt);
  wire v_room = !v_o_full;
  wire v_push = receive_en & v_room;

  assign can_receive = v_room;
  assign o_data = {v_o_e1, v_o_e0};
  assign o_wsalt = v_o_wsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_o_e0 <= 34'd0;
      v_o_e1 <= 34'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_o_e0 <= ((v_push & (!v_o_widx)) ? data_write_in : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? data_write_in : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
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

  reg [1:0] v_rsalt_q;

  wire v_i_empty = i_wsalt == v_rsalt_q;
  wire v_has_item = !v_i_empty;
  wire v_i_ridx = v_rsalt_q[0] ^ v_rsalt_q[1];
  wire [33:0] v_i_item = v_i_ridx ? i_data[67:34] : i_data[33:0];
  wire v_take = v_has_item & drop_item;

  assign data_read_out = v_i_item;
  assign has_data = v_has_item;
  assign i_rsalt = v_rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_rsalt_q <= 2'd0;
    end else begin
      v_rsalt_q <= (v_take ? (v_rsalt_q ^ (v_i_ridx ? 2'd2 : 2'd1)) : v_rsalt_q);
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
