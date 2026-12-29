// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/fsm_adder.ddl -o examples/fsm_adder.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module fsm_adder_core (
    input         clk,
    input         rst_n,
    input  [1:0]  src_wsalt,
    output [1:0]  src_rsalt,
    input  [63:0] src_data,
    output [1:0]  dst_wsalt,
    input  [1:0]  dst_rsalt,
    output [63:0] dst_data
);

  reg [1:0] v_state;
  reg [1:0] v_src_rsalt_q;
  reg [31:0] v_dst_e0;
  reg [31:0] v_dst_e1;
  reg [1:0] v_dst_wsalt_q;
  reg [31:0] v_a_r;
  reg [31:0] v_b_r;

  wire v_src_empty = src_wsalt == v_src_rsalt_q;
  wire w_7 = !v_src_empty;
  wire v_src_ridx = v_src_rsalt_q[0] ^ v_src_rsalt_q[1];
  wire [31:0] v_src_item = v_src_ridx ? src_data[63:32] : src_data[31:0];
  wire v_dst_full = v_dst_wsalt_q == (~dst_rsalt);
  wire v_dst_widx = v_dst_wsalt_q[0] ^ v_dst_wsalt_q[1];
  wire v_in_s0 = v_state == 2'd0;
  wire v_in_s1 = v_state == 2'd1;
  wire v_in_s2 = v_state == 2'd2;
  wire v_fire_s0 = v_in_s0 & w_7;
  wire v_fire_s1 = v_in_s1 & w_7;
  wire v_fire_s2 = v_in_s2 & (!v_dst_full);
  wire [31:0] w_39 = v_a_r + v_b_r;
  wire v_src_take = v_fire_s0 | v_fire_s1;

  assign src_rsalt = v_src_rsalt_q;
  assign dst_wsalt = v_dst_wsalt_q;
  assign dst_data = {v_dst_e1, v_dst_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      v_state <= 2'd0;
      v_src_rsalt_q <= 2'd0;
      v_dst_e0 <= 32'd0;
      v_dst_e1 <= 32'd0;
      v_dst_wsalt_q <= 2'd0;
      v_a_r <= 32'd0;
      v_b_r <= 32'd0;
    end else begin
      v_state <= (((v_fire_s0 | v_fire_s1) | v_fire_s2) ? (v_fire_s0 ? 2'd1 : (v_fire_s1 ? 2'd2 : (v_fire_s2 ? 2'd0 : 2'd0))) : v_state);
      v_src_rsalt_q <= (v_src_take ? (v_src_rsalt_q ^ (v_src_ridx ? 2'd2 : 2'd1)) : v_src_rsalt_q);
      v_dst_e0 <= ((v_fire_s2 & (!v_dst_widx)) ? w_39 : v_dst_e0);
      v_dst_e1 <= ((v_fire_s2 & v_dst_widx) ? w_39 : v_dst_e1);
      v_dst_wsalt_q <= (v_fire_s2 ? (v_dst_wsalt_q ^ (v_dst_widx ? 2'd2 : 2'd1)) : v_dst_wsalt_q);
      v_a_r <= (v_fire_s0 ? v_src_item : v_a_r);
      v_b_r <= (v_fire_s1 ? v_src_item : v_b_r);
    end
  end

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

module fsm_adder (
    input         clk,
    input         rst_n,
    output        src_can_receive,
    input         src_receive_en,
    input  [31:0] src_data_write_in,
    output        dst_has_data,
    input         dst_drop_item,
    output [31:0] dst_data_read_out
);

  wire [1:0] src_wsalt;
  wire [1:0] src_rsalt;
  wire [63:0] src_data;
  wire [1:0] dst_wsalt;
  wire [1:0] dst_rsalt;
  wire [63:0] dst_data;

  ddl_wport_to_salt_32 u_src_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (src_wsalt),
    .o_rsalt       (src_rsalt),
    .o_data        (src_data),
    .can_receive   (src_can_receive),
    .receive_en    (src_receive_en),
    .data_write_in (src_data_write_in)
  );

  ddl_salt_to_rport_32 u_dst_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .i_wsalt       (dst_wsalt),
    .i_rsalt       (dst_rsalt),
    .i_data        (dst_data),
    .has_data      (dst_has_data),
    .drop_item     (dst_drop_item),
    .data_read_out (dst_data_read_out)
  );

  fsm_adder_core u_fsm_adder_core (
    .clk       (clk),
    .rst_n     (rst_n),
    .src_wsalt (src_wsalt),
    .src_rsalt (src_rsalt),
    .src_data  (src_data),
    .dst_wsalt (dst_wsalt),
    .dst_rsalt (dst_rsalt),
    .dst_data  (dst_data)
  );

endmodule
