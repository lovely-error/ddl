// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/fanout.ddl -o examples/fanout.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module scale (
    input         clk,
    input         rst_n,
    input  [1:0]  src_wsalt,
    output [1:0]  src_rsalt,
    input  [63:0] src_data,
    output [1:0]  dst_wsalt,
    input  [1:0]  dst_rsalt,
    output [63:0] dst_data
);

  reg v_v0;
  reg [1:0] v_src_rsalt_q;
  reg [31:0] v_dst_e0;
  reg [31:0] v_dst_e1;
  reg [1:0] v_dst_wsalt_q;
  reg [31:0] v_x_s1;

  wire v_dst_full = v_dst_wsalt_q == (~dst_rsalt);
  wire v_shift1 = !v_dst_full;
  wire v_src_ridx = v_src_rsalt_q[0] ^ v_src_rsalt_q[1];
  wire [31:0] v_src_item = v_src_ridx ? src_data[63:32] : src_data[31:0];
  wire [31:0] v_doubled = v_x_s1 + v_x_s1;
  wire v_shift0 = (!v_v0) | v_shift1;
  wire v_src_empty = src_wsalt == v_src_rsalt_q;
  wire v_src_present = !v_src_empty;
  wire v_push = v_shift1 & v_v0;
  wire v_dst_widx = v_dst_wsalt_q[0] ^ v_dst_wsalt_q[1];
  wire v_take = v_src_present & v_shift0;

  assign dst_data = {v_dst_e1, v_dst_e0};
  assign dst_wsalt = v_dst_wsalt_q;
  assign src_rsalt = v_src_rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_v0 <= 1'b0;
      v_src_rsalt_q <= 2'd0;
      v_dst_e0 <= 32'd0;
      v_dst_e1 <= 32'd0;
      v_dst_wsalt_q <= 2'd0;
      v_x_s1 <= 32'd0;
    end else begin
      v_v0 <= (v_shift0 ? v_src_present : v_v0);
      v_src_rsalt_q <= (v_take ? (v_src_rsalt_q ^ (v_src_ridx ? 2'd2 : 2'd1)) : v_src_rsalt_q);
      v_dst_e0 <= ((v_push & (!v_dst_widx)) ? v_doubled : v_dst_e0);
      v_dst_e1 <= ((v_push & v_dst_widx) ? v_doubled : v_dst_e1);
      v_dst_wsalt_q <= (v_push ? (v_dst_wsalt_q ^ (v_dst_widx ? 2'd2 : 2'd1)) : v_dst_wsalt_q);
      v_x_s1 <= (v_shift0 ? v_src_item : v_x_s1);
    end
  end

endmodule

module ddl_salt_to_wport_32 (
    input         clk,
    input         rst_n,
    input  [1:0]  i_wsalt,
    output [1:0]  i_rsalt,
    input  [63:0] i_data,
    input         can_receive,
    output        receive_en,
    output [31:0] data_write_in
);

  reg [1:0] v_rsalt_q;

  wire v_i_empty = i_wsalt == v_rsalt_q;
  wire v_has_item = !v_i_empty;
  wire v_i_ridx = v_rsalt_q[0] ^ v_rsalt_q[1];
  wire [31:0] v_i_item = v_i_ridx ? i_data[63:32] : i_data[31:0];
  wire v_take = v_has_item & can_receive;

  assign data_write_in = v_i_item;
  assign receive_en = v_take;
  assign i_rsalt = v_rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_rsalt_q <= 2'd0;
    end else begin
      v_rsalt_q <= (v_take ? (v_rsalt_q ^ (v_i_ridx ? 2'd2 : 2'd1)) : v_rsalt_q);
    end
  end

endmodule

module ddl_merge_2x32 (
    input         clk,
    input         rst_n,
    input  [1:0]  i0_wsalt,
    output [1:0]  i0_rsalt,
    input  [63:0] i0_data,
    input  [1:0]  i1_wsalt,
    output [1:0]  i1_rsalt,
    input  [63:0] i1_data,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [63:0] o_data
);

  reg [1:0] v_i0_rsalt_q;
  reg [1:0] v_i1_rsalt_q;
  reg [31:0] v_o_e0;
  reg [31:0] v_o_e1;
  reg [1:0] v_o_wsalt_q;
  reg v_turn;

  wire v_o_widx = v_o_wsalt_q[0] ^ v_o_wsalt_q[1];
  wire v_o_full = v_o_wsalt_q == (~o_rsalt);
  wire v_room = !v_o_full;
  wire v_i0_empty = i0_wsalt == v_i0_rsalt_q;
  wire v_i0_offered = !v_i0_empty;
  wire v_i0_ridx = v_i0_rsalt_q[0] ^ v_i0_rsalt_q[1];
  wire [31:0] v_i0_item = v_i0_ridx ? i0_data[63:32] : i0_data[31:0];
  wire v_i1_empty = i1_wsalt == v_i1_rsalt_q;
  wire v_i1_offered = !v_i1_empty;
  wire v_i1_ridx = v_i1_rsalt_q[0] ^ v_i1_rsalt_q[1];
  wire [31:0] v_i1_item = v_i1_ridx ? i1_data[63:32] : i1_data[31:0];
  wire v_grant0 = v_i0_offered & ((v_turn == 1'b0) | ((v_turn == 1'b1) & (!v_i1_offered)));
  wire v_grant1 = v_i1_offered & (((v_turn == 1'b0) & (!v_i0_offered)) | (v_turn == 1'b1));
  wire v_push = (v_grant0 | v_grant1) & v_room;
  wire [31:0] v_item = v_grant1 ? v_i1_item : v_i0_item;
  wire v_take0 = v_grant0 & v_push;
  wire v_take1 = v_grant1 & v_push;

  assign o_data = {v_o_e1, v_o_e0};
  assign o_wsalt = v_o_wsalt_q;
  assign i0_rsalt = v_i0_rsalt_q;
  assign i1_rsalt = v_i1_rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_i0_rsalt_q <= 2'd0;
      v_i1_rsalt_q <= 2'd0;
      v_o_e0 <= 32'd0;
      v_o_e1 <= 32'd0;
      v_o_wsalt_q <= 2'd0;
      v_turn <= 1'b0;
    end else begin
      v_i0_rsalt_q <= (v_take0 ? (v_i0_rsalt_q ^ (v_i0_ridx ? 2'd2 : 2'd1)) : v_i0_rsalt_q);
      v_i1_rsalt_q <= (v_take1 ? (v_i1_rsalt_q ^ (v_i1_ridx ? 2'd2 : 2'd1)) : v_i1_rsalt_q);
      v_o_e0 <= ((v_push & (!v_o_widx)) ? v_item : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? v_item : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
      v_turn <= ((v_grant1 & v_room) ? 1'b0 : ((v_grant0 & v_room) ? 1'b1 : v_turn));
    end
  end

endmodule

module ddl_split_2x32 (
    input         clk,
    input         rst_n,
    input  [1:0]  i_wsalt,
    output [1:0]  i_rsalt,
    input  [63:0] i_data,
    output [1:0]  o0_wsalt,
    input  [1:0]  o0_rsalt,
    output [63:0] o0_data,
    output [1:0]  o1_wsalt,
    input  [1:0]  o1_rsalt,
    output [63:0] o1_data
);

  reg [1:0] v_i_rsalt_q;
  reg [31:0] v_o0_e0;
  reg [31:0] v_o0_e1;
  reg [1:0] v_o0_wsalt_q;
  reg [31:0] v_o1_e0;
  reg [31:0] v_o1_e1;
  reg [1:0] v_o1_wsalt_q;

  wire v_i_empty = i_wsalt == v_i_rsalt_q;
  wire v_i_ridx = v_i_rsalt_q[0] ^ v_i_rsalt_q[1];
  wire [31:0] v_i_item = v_i_ridx ? i_data[63:32] : i_data[31:0];
  wire v_o0_widx = v_o0_wsalt_q[0] ^ v_o0_wsalt_q[1];
  wire v_o0_full = v_o0_wsalt_q == (~o0_rsalt);
  wire v_o1_widx = v_o1_wsalt_q[0] ^ v_o1_wsalt_q[1];
  wire v_o1_full = v_o1_wsalt_q == (~o1_rsalt);
  wire v_all_room = (!v_o0_full) & (!v_o1_full);
  wire v_take = (!v_i_empty) & v_all_room;

  assign o0_data = {v_o0_e1, v_o0_e0};
  assign o0_wsalt = v_o0_wsalt_q;
  assign o1_data = {v_o1_e1, v_o1_e0};
  assign o1_wsalt = v_o1_wsalt_q;
  assign i_rsalt = v_i_rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_i_rsalt_q <= 2'd0;
      v_o0_e0 <= 32'd0;
      v_o0_e1 <= 32'd0;
      v_o0_wsalt_q <= 2'd0;
      v_o1_e0 <= 32'd0;
      v_o1_e1 <= 32'd0;
      v_o1_wsalt_q <= 2'd0;
    end else begin
      v_i_rsalt_q <= (v_take ? (v_i_rsalt_q ^ (v_i_ridx ? 2'd2 : 2'd1)) : v_i_rsalt_q);
      v_o0_e0 <= ((v_take & (!v_o0_widx)) ? v_i_item : v_o0_e0);
      v_o0_e1 <= ((v_take & v_o0_widx) ? v_i_item : v_o0_e1);
      v_o0_wsalt_q <= (v_take ? (v_o0_wsalt_q ^ (v_o0_widx ? 2'd2 : 2'd1)) : v_o0_wsalt_q);
      v_o1_e0 <= ((v_take & (!v_o1_widx)) ? v_i_item : v_o1_e0);
      v_o1_e1 <= ((v_take & v_o1_widx) ? v_i_item : v_o1_e1);
      v_o1_wsalt_q <= (v_take ? (v_o1_wsalt_q ^ (v_o1_widx ? 2'd2 : 2'd1)) : v_o1_wsalt_q);
    end
  end

endmodule

module fanout_core (
    input         clk,
    input         rst_n,
    input  [1:0]  hi_wsalt,
    output [1:0]  hi_rsalt,
    input  [63:0] hi_data,
    input  [1:0]  lo_wsalt,
    output [1:0]  lo_rsalt,
    input  [63:0] lo_data,
    output [1:0]  out_a_wsalt,
    input  [1:0]  out_a_rsalt,
    output [63:0] out_a_data
);

  wire [1:0] picked_wsalt;
  wire [1:0] picked_rsalt;
  wire [63:0] picked_data;
  wire [1:0] scaled_wsalt;
  wire [1:0] scaled_rsalt;
  wire [63:0] scaled_data;
  wire [1:0] copy_wsalt;
  wire [1:0] copy_rsalt;
  wire [63:0] copy_data;
  wire u_sink_ext_a_can_receive;
  wire u_sink_ext_a_receive_en;
  wire [31:0] u_sink_ext_a_data_write_in;

  ddl_merge_2x32 u_ddl_merge_2x32 (
    .clk      (clk),
    .rst_n    (rst_n),
    .i0_wsalt (hi_wsalt),
    .i0_rsalt (hi_rsalt),
    .i0_data  (hi_data),
    .i1_wsalt (lo_wsalt),
    .i1_rsalt (lo_rsalt),
    .i1_data  (lo_data),
    .o_wsalt  (picked_wsalt),
    .o_rsalt  (picked_rsalt),
    .o_data   (picked_data)
  );

  scale u_scale (
    .clk       (clk),
    .rst_n     (rst_n),
    .src_wsalt (picked_wsalt),
    .src_rsalt (picked_rsalt),
    .src_data  (picked_data),
    .dst_wsalt (scaled_wsalt),
    .dst_rsalt (scaled_rsalt),
    .dst_data  (scaled_data)
  );

  ddl_split_2x32 u_ddl_split_2x32 (
    .clk      (clk),
    .rst_n    (rst_n),
    .i_wsalt  (scaled_wsalt),
    .i_rsalt  (scaled_rsalt),
    .i_data   (scaled_data),
    .o0_wsalt (out_a_wsalt),
    .o0_rsalt (out_a_rsalt),
    .o0_data  (out_a_data),
    .o1_wsalt (copy_wsalt),
    .o1_rsalt (copy_rsalt),
    .o1_data  (copy_data)
  );

  ddl_salt_to_wport_32 u_sink_ext_a_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .i_wsalt       (copy_wsalt),
    .i_rsalt       (copy_rsalt),
    .i_data        (copy_data),
    .can_receive   (u_sink_ext_a_can_receive),
    .receive_en    (u_sink_ext_a_receive_en),
    .data_write_in (u_sink_ext_a_data_write_in)
  );

  sink_ext u_sink_ext (
    .clk             (clk),
    .rst_n           (rst_n),
    .a_can_receive   (u_sink_ext_a_can_receive),
    .a_receive_en    (u_sink_ext_a_receive_en),
    .a_data_write_in (u_sink_ext_a_data_write_in)
  );

endmodule

module ddl_wport_to_salt_32 (
    input         clk,
    input         rst_n,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [63:0] o_data,
    output        can_receive,
    input         receive_en,
    input  [31:0] data_write_in
);

  reg [31:0] v_o_e0;
  reg [31:0] v_o_e1;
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
      v_o_e0 <= 32'd0;
      v_o_e1 <= 32'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_o_e0 <= ((v_push & (!v_o_widx)) ? data_write_in : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? data_write_in : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
    end
  end

endmodule

module ddl_salt_to_rport_32 (
    input         clk,
    input         rst_n,
    input  [1:0]  i_wsalt,
    output [1:0]  i_rsalt,
    input  [63:0] i_data,
    output        has_data,
    input         drop_item,
    output [31:0] data_read_out
);

  reg [1:0] v_rsalt_q;

  wire v_i_empty = i_wsalt == v_rsalt_q;
  wire v_has_item = !v_i_empty;
  wire v_i_ridx = v_rsalt_q[0] ^ v_rsalt_q[1];
  wire [31:0] v_i_item = v_i_ridx ? i_data[63:32] : i_data[31:0];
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

module fanout (
    input         clk,
    input         rst_n,
    output        hi_can_receive,
    input         hi_receive_en,
    input  [31:0] hi_data_write_in,
    output        lo_can_receive,
    input         lo_receive_en,
    input  [31:0] lo_data_write_in,
    output        out_a_has_data,
    input         out_a_drop_item,
    output [31:0] out_a_data_read_out
);

  wire [1:0] hi_wsalt;
  wire [1:0] hi_rsalt;
  wire [63:0] hi_data;
  wire [1:0] lo_wsalt;
  wire [1:0] lo_rsalt;
  wire [63:0] lo_data;
  wire [1:0] out_a_wsalt;
  wire [1:0] out_a_rsalt;
  wire [63:0] out_a_data;

  ddl_wport_to_salt_32 u_hi_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (hi_wsalt),
    .o_rsalt       (hi_rsalt),
    .o_data        (hi_data),
    .can_receive   (hi_can_receive),
    .receive_en    (hi_receive_en),
    .data_write_in (hi_data_write_in)
  );

  ddl_wport_to_salt_32 u_lo_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (lo_wsalt),
    .o_rsalt       (lo_rsalt),
    .o_data        (lo_data),
    .can_receive   (lo_can_receive),
    .receive_en    (lo_receive_en),
    .data_write_in (lo_data_write_in)
  );

  ddl_salt_to_rport_32 u_out_a_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .i_wsalt       (out_a_wsalt),
    .i_rsalt       (out_a_rsalt),
    .i_data        (out_a_data),
    .has_data      (out_a_has_data),
    .drop_item     (out_a_drop_item),
    .data_read_out (out_a_data_read_out)
  );

  fanout_core u_fanout_core (
    .clk         (clk),
    .rst_n       (rst_n),
    .hi_wsalt    (hi_wsalt),
    .hi_rsalt    (hi_rsalt),
    .hi_data     (hi_data),
    .lo_wsalt    (lo_wsalt),
    .lo_rsalt    (lo_rsalt),
    .lo_data     (lo_data),
    .out_a_wsalt (out_a_wsalt),
    .out_a_rsalt (out_a_rsalt),
    .out_a_data  (out_a_data)
  );

endmodule
